# Conversation Recorder Firmware

Firmware for an XIAO ESP32-S3 Plus mounted on a Seeed reSpeaker XVF3800
four-microphone array. The device is a bridge: it captures always on, uses
ESP-SR VADNet on the ESP32-S3 only to decide when a conversation starts, and
from that moment streams every sample as framed 16 kHz mono PCM over the
native USB CDC port, without gaps, until a minute of silence ends it.

A session opens only when VADNet reports human speech **and** a receiver is
announcing itself with `PING`. While a session is open nothing is analysed,
filtered, or dropped: pauses, breaths, and room tone are all recorded. Speech
detection, buffering, and backpressure run on the device. The only transport
is USB; there is no Wi-Fi, TCP, or discovery path.

## Architecture

```mermaid
flowchart LR
  X["XVF3800<br/>I2S master"] -->|"48 kHz, 32-bit stereo"| A["audio task"]
  A -->|"16 kHz mono"| V["ESP-SR VADNet"]
  V -->|"speech / non-speech"| R["recorder"]
  A --> R
  R --> Q["PSRAM queue<br/>4 MB"]
  Q --> U["USB CDC<br/>CREC records"]
  R -->|"state"| L["XVF3800 LED ring"]
  R -->|"state"| S["XIAO status LED"]
```

Data path:

1. The XVF3800 provides a 48 kHz, 32-bit stereo I2S stream.
2. The audio task extracts the ASR-routed channel, converts to 16-bit mono,
   filters, and resamples the measured input rate to 16 kHz.
3. ESP-SR VADNet classifies the 16 kHz mono stream.
4. The recorder opens a session on speech with a receiver present, flushes the
   pre-roll, and queues every block until a minute of silence closes it.
5. The USB transport drains the queue over the native USB port. Slots are
   released only after the USB side acknowledges them.

## Repository layout

| Path | Purpose |
|---|---|
| `src/main.rs` | Peripheral setup, thread wiring, status loop |
| `src/audio.rs` | I2S capture, channel extraction, measured-rate resampling to 16 kHz |
| `src/recorder.rs` | Speech gate, pre-roll, gapless queue producer |
| `src/queue.rs` | Fixed-slot PSRAM ring with acknowledgement-driven reclamation |
| `src/usb.rs` | USB CDC transport, ACK and PING handling, resume |
| `src/protocol.rs` | Record encoding/decoding, ACK and PING parser |
| `src/xvf3800.rs` | I2C firmware probe, ASR routing, LED ring |
| `src/vadnet.rs` | Rust wrapper for the ESP-SR VADNet bridge |
| `src/config.rs` | Build-time configuration |
| `components/vadnet_bridge/` | ESP-SR VADNet bridge |
| `components_esp32s3.lock` | Resolved ESP-IDF component versions |
| `firmware-assets/` | VADNet model blob and partition table for flashing |
| `partitions.csv` | Custom partition table |
| `sdkconfig.defaults` | ESP-IDF defaults |
| `build.rs` | ESP-IDF build environment integration |

## Prerequisites

- ESP32-S3 Rust toolchain (`espup`, `esp` toolchain).
- ESP-IDF v5.4, activated in the environment.
- `ldproxy` for linking.
- `espflash` for flashing. On Windows hosts see [Flashing from WSL](#flashing-from-wsl-windows-hosts);
  the unsigned Windows build is blocked by Smart App Control.
- Python 3.10+ if running ESP-IDF tooling that requires it.

The development container builds only. It has no USB subsystem, so flashing
runs from a WSL shell or the Windows host instead — see [Flash](#flash).

## Build

Fresh container, first time:

```sh
# If the image does not already provide the Xtensa Rust toolchain:
cargo install espup --locked
espup install --targets esp32s3
. "$HOME/export-esp.sh"

# Install the linker proxy with the host toolchain, not the esp toolchain:
cargo +stable install ldproxy --locked

cargo build --release
```

Subsequent builds only need:

```sh
cargo build --release
```

Artifact:

```text
target/xtensa-esp32s3-espidf/release/conversation-recorder
```

The first build compiles ESP-IDF and ESP-SR through `esp-idf-sys` and takes
several minutes. Use `cargo build -vv` for progress.

The devcontainer uses `espressif/idf-rust:all_latest`. `.cargo/config.toml`
sets `ESP_IDF_TOOLS_INSTALL_DIR = "fromenv"` because the image activates an
ESP-IDF environment, and pins `ESP_IDF_VERSION = "v5.4"`.

If `cargo +stable` is unavailable, install the host toolchain first:

```sh
rustup toolchain install stable
```

If ESP-IDF's CMake rejects the Xtensa GCC version, the compiler installed by
`espup` is shadowing the container's IDF toolchain. Put the IDF compiler first
on `PATH`:

```sh
export PATH="/opt/esp/tools/xtensa-esp-elf/esp-14.2.0_20260121/xtensa-esp-elf/bin:$PATH"
```

## Configuration

All build-time settings live in `src/config.rs`.

| Setting | Default | Notes |
|---|---|---|
| `I2S_RATE` | `48_000` | 48 kHz master image |
| `I2S_SLAVE` | `true` | XVF3800 drives BCLK/WS |
| `I2S_BITS` | `32` | Slot width: 16 for v1.0.5 master, 32 for v1.0.9 |
| `I2S_CHANNEL` | `0` | Routed ASR lane; use `1` for the default right ASR lane |
| `MIN_SPEECH_MS` | `300` | VADNet speech required before the gate opens |
| `PRE_ROLL_MS` | `5_000` | Audio retained before the gate and flushed first |
| `SILENCE_TIMEOUT_MS` | `60_000` | Session ends after this much continuous non-speech |
| `HOST_READY_TIMEOUT_MS` | `2_000` | A receiver must have pinged this recently |
| `RING_SPEECH_HOLD_MS` | `400` | Keep the blue DoA ring this long after speech stops |
| `QUEUE_BYTES` | `4 MB` | Unacknowledged audio buffer |

## Flash

Three regions go on the device: the application (plus bootloader) at `0x10000`,
the VADNet model blob at `0x400000`, and the custom partition table at `0x8000`.

`espflash flash` writes its own default partition table at `0x8000`, and that
table has no `model` entry. So the model bytes and the custom table have to be
written **after** the app. Running the three commands in this order is the whole
procedure:

```sh
espflash flash --port /dev/ttyACM0 --chip esp32s3 \
  target/xtensa-esp32s3-espidf/release/conversation-recorder
espflash write-bin 0x400000 firmware-assets/srmodels.bin --port /dev/ttyACM0 --chip esp32s3
espflash write-bin 0x8000 firmware-assets/partition-table.bin --port /dev/ttyACM0 --chip esp32s3
```

Connection options (`--port`, `--chip`, `--baud`) belong to the subcommand, so
they go after `flash` / `write-bin` / `monitor`; before it they are rejected.

Add `--monitor` to the first command to see the boot log; the two `write-bin`
commands must not hold the port. Only the app region changes between firmware
revisions, so for a plain firmware update the first command alone is enough —
unless the device has never had the model and table written.

The table defines `factory` at `0x10000` (4 MB) and `model` at `0x400000`
(3 MB). `firmware-assets/` ships the matching `srmodels.bin`
(`CONFIG_SR_VADN_VADNET1_MEDIUM=y`) and partition table.

### Flashing from WSL (Windows hosts)

espflash's Windows builds are not code-signed. On Windows 11 with Smart App
Control enforcing (`HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy`,
`VerifiedAndReputablePolicyState = 1`) the unsigned `espflash.exe` is blocked by
the kernel and every subcommand fails with "An Application Control policy has
blocked this file". Smart App Control has no per-application override, and
`Unblock-File` does not apply to it. The WSL route avoids the policy entirely.

1. Share the device with WSL. From **Windows PowerShell**:

   ```powershell
   usbipd list                        # find the XIAO; it shows as 303a:1001
   usbipd bind --busid <id>           # once per device; needs admin
   usbipd attach --wsl --busid <id>
   ```

   A device already listed as `Shared` has been bound and only needs `attach`.

2. Install espflash in WSL. The devcontainer's `~/.cargo/bin/espflash` is on the
   container's own filesystem and is not visible from a WSL shell, so use the
   prebuilt Linux binary:

   ```sh
   cd ~
   curl -LO https://github.com/esp-rs/espflash/releases/download/v4.7.0/espflash-x86_64-unknown-linux-gnu.zip
   python3 -m zipfile -e espflash-x86_64-unknown-linux-gnu.zip .
   chmod +x espflash
   ./espflash --version
   ```

   `python3 -m zipfile -e` avoids needing `unzip`; it does not preserve the
   executable bit, hence the `chmod`. `cargo install espflash --locked` also
   works if WSL has a Rust toolchain.

3. Flash from the repo, which WSL sees at `/mnt/c/<path>`:

   ```sh
   ls /dev/ttyACM*                    # expect /dev/ttyACM0
   cd /mnt/c/Users/Rakii/conversation-recorder

   ~/espflash flash --port /dev/ttyACM0 --chip esp32s3 \
     target/xtensa-esp32s3-espidf/release/conversation-recorder
   ~/espflash write-bin 0x400000 firmware-assets/srmodels.bin --port /dev/ttyACM0 --chip esp32s3
   ~/espflash write-bin 0x8000 firmware-assets/partition-table.bin --port /dev/ttyACM0 --chip esp32s3
   ```

   If the port gives permission denied: `sudo usermod -aG dialout $USER`, then
   log out and back in.

4. Hand the port back to Windows when finished:

   ```powershell
   usbipd detach --busid <id>
   ```

### Flashing from Windows without espflash

`esptool` is a Python package, so no unsigned executable is involved and Smart
App Control does not apply. One command writes all four regions, so the ordering
rule above is unnecessary:

```powershell
python -m pip install esptool

esptool.py --chip esp32s3 --port COM3 write_flash `
  0x0      target\xtensa-esp32s3-espidf\release\bootloader.bin `
  0x8000   firmware-assets\partition-table.bin `
  0x10000  target\xtensa-esp32s3-espidf\release\conversation-recorder `
  0x400000 firmware-assets\srmodels.bin
```

`bootloader.bin` is produced by the build next to the application ELF.

Expected boot and runtime logs:

```text
XVF3800 firmware v1.0.9
I2S configured 48000 Hz, observed 4799x Hz
vadnet: VADNet vadnet1_medium ready: chunk=... rate=16000 threshold=0.500 energy=-45.0 dBFS
usb: host attached
```

## XVF3800 requirements

The array must run an **I2S** firmware image, not the USB image.

| Configuration | Image | Firmware settings |
|---|---|---|
| 48 kHz master, XIAO slave | `respeaker_44mm_i2s_c48k2ch_v1.0.0.bin` or `respeaker_xvf3800_i2s_master_v1.0.9_48k.bin` | `I2S_RATE = 48_000`, `I2S_SLAVE = true`, `I2S_BITS = 32` |
| 48 kHz master (old v1.0.5 DFU image) | `respeaker_xvf3800_i2s_master_dfu_firmware_v1.0.5_48k.bin` | `I2S_RATE = 48_000`, `I2S_SLAVE = true`, `I2S_BITS = 16` |
| 16 kHz slave | `respeaker_xvf3800_i2s_slave_v1.0.9_16k.bin` | `I2S_RATE = 16_000`, `I2S_SLAVE = false`, `I2S_BITS = 32` |

XVF parameters are volatile across reset. The firmware reapplies
`AEC_ASROUTONOFF=1` and `AUDIO_MGR_OP_L=[7,3]` on every boot. If the routing
writes are rejected, set `I2S_CHANNEL = 1` to use the firmware's default
right-channel ASR output.

The firmware version is logged at boot. Speech detection does not depend on
XVF firmware features; VADNet runs entirely on the ESP32-S3.

### Pinout

| Signal | XIAO pin |
|---|---|
| I2S BCLK | GPIO8 |
| I2S WS | GPIO7 |
| I2S DIN (XVF → ESP) | GPIO43 |
| I2C SDA | GPIO5 |
| I2C SCL | GPIO6 |
| Status LED | GPIO21, active low |
| USB D− | GPIO19 |
| USB D+ | GPIO20 |

XVF3800 I2C address: `0x2C`.

## Runtime behavior

### Capture

- The XVF3800 supplies 48 kHz, 32-bit stereo I2S as master.
- The audio task extracts the configured channel, converts to 16-bit mono,
  applies a sixth-order low-pass at 7.2 kHz, and resamples to 16 kHz.
- The actual input rate is measured over the first two seconds. A nominal
  48 kHz stream is still resampled through the same fractional phase
  accumulator.

### Speech detection

- ESP-SR VADNet (`vadnet1_medium`) runs on the ESP32-S3 and classifies the
  16 kHz mono stream. Its model is loaded from the `model` flash partition.
- VADNet is the only speech model. If it fails to initialize, the audio task
  exits with an error instead of falling back to XVF or energy heuristics.
- VADNet runs in mode 2 with a 250 ms minimum speech duration, a 0.5 detection
  threshold, and a -45 dBFS energy threshold.
- VADNet is used only to open and close a session. Inside an open session its
  verdict does not touch the audio: there is no zero-crossing guard, no energy
  floor, and no transient rejection, because each of those dropped speech.
- The gate opens after `MIN_SPEECH_MS` (300 ms) of continuous VADNet speech
  while a receiver is ready, then flushes the 5 s pre-roll, so the first word
  is not lost to the detector's latency.
- VADNet distinguishes speech from noise. It does not identify speakers and
  does not reject music, TV, or other non-target voices that it classifies as
  speech.

### Segmentation

| Event | Behavior |
|---|---|
| 300 ms VADNet speech and receiver ready | Open session; flush 5 s pre-roll |
| Any block while open | Queued and sent, speech or not |
| Pause < 60 s | Same session, no gap |
| 60 s of continuous non-speech | End session (`reason 0`) |
| Queue overflow | End session (`reason 1`) |

One meeting is one session: one `START`, one `END`, one file. There is no
duration cap and no holdback: audio is queued for the whole session, so the
closing minute of silence is recorded in full and occupies about 1.9 MB of the
4 MB queue. Sample offsets are `u32` at 16 kHz, which wraps after about 74 h.

### Queue and backpressure

- 4 MB PSRAM ring of fixed slots: `START`, `AUDIO` (≤1600 samples / 100 ms),
  and `END`.
- Audio is produced at 32 KB/s (16 kHz × 2 bytes).
- The USB transport sends continuously; slots are freed only after an ACK.
- An unresponsive USB reader accumulates approximately 128 s of audio. At full
  capacity the session ends with `reason 1`, which always fits because
  `push_audio` keeps one slot free; the next speech with a receiver present
  opens a new session once ACKs free space.
- The queue is volatile. Power loss discards unacknowledged audio. There is no
  SD card or flash spool.

### LED

The XIAO status LED uses GPIO21, active low.

| Condition | Pattern |
|---|---|
| Audio not ready or USB detached | 100 ms on / 200 ms period |
| Backlog > 256 KB | 500 ms on / 1000 ms period |
| Recording | Solid on |
| Idle, no receiver pinging | 100 ms on / 1000 ms period |
| Idle, receiver ready | 50 ms on / 2000 ms period |

The loop samples every 10 ms, at or below every pattern's on-time, so no pulse
is skipped. The two idle rows matter when the gate is closed: a dark LED no
longer has to be read as "hung".

The XIAO LED follows the open/closed session, not instantaneous speech. It
stays solid through the 60 s silence wait and turns off when `END` is queued.

The XVF3800 LED ring reflects the recorder's session state:

| Ring | Meaning |
|---|---|
| Off | No session open, or silence hold |
| Blue DoA segment | Session committed; speech is being recorded |

While VADNet reports speech, the ring runs the XVF DoA effect with a black base
color and a blue direction color. Only the LEDs for the current sound direction
light. This is the XVF's internal DoA rendering; the ESP32 does not read the
angle. After `RING_SPEECH_HOLD_MS` (400 ms) without speech, the ring turns off
and stays off through the 60 s silence timeout until `END`. The XIAO LED remains
on during that hold. The ring never lights without an open session.

The ring reaches blue about 0.35–0.45 s after speech onset: the gate needs
`MIN_SPEECH_MS` (300 ms), plus an audio block and the XVF task's 50 ms poll.
Utterances shorter than that window never open a session.

## USB output

The device enumerates as a USB CDC serial device. The ESP-IDF console shares
the port, so records are framed with a magic value and a reader must resync
past log text.

- `START` carries session identity, sample format, and starting offset.
- `AUDIO` carries raw s16le PCM.
- `END` closes the segment with a reason code.
- The reader ACKs received sample counts; the device frees queued slots only
  after the ACK.
- The reader sends `PING` every 500 ms. The device keeps the gate closed until
  it has seen a `PING` within `HOST_READY_TIMEOUT_MS`, so nothing is recorded
  without a receiver to take it.
- Each record is written in one short write into an 8 KB TX ring, so a console
  line cannot split an audio record.
- If the link drops, the device rewinds to the last ACK. On reconnect it resends
  `START` with that sample offset and continues from there.

## Wire protocol

All fields little-endian. Record header, 12 bytes:

```text
u32 magic = 0x43455243 ("CREC")
u8  version = 1
u8  type
u16 flags
u32 payload length
```

| Type | Value | Payload |
|---|---|---|
| `START` | `1` | `u32 session_id`, `u32 first_sample`, `u32 sample_rate`, `u16 channels`, `u16 bits`, `u64 start_unix_ms`, `u64 device_uptime_ms`, `u8 device_id[16]` |
| `AUDIO` | `2` | Raw s16le PCM |
| `END` | `3` | `u32 session_id`, `u32 total_samples`, `u8 reason`, `u8 reserved[3]`, `u32 crc32` |
| `PING` | `0x80` | Host to device; `u32 reserved[2]`, ignored. Readiness beacon |
| `ACK` | `0x81` | `u32 session_id`, `u32 acked_samples` |

`END.reason`: `0` silence timeout, `1` queue overflow. `2` is reserved and no
longer emitted; the segment cap was removed.
`END.crc32` is currently `0` (not provided). ACK header flag bit 0 marks the
final ACK sent after `END`.

Firmware and receiver are updated together: a receiver that does not send
`PING` never opens a session.

## Failure modes

| Failure | Behavior |
|---|---|
| No receiver pinging | Gate stays closed; nothing is queued or sent |
| USB detached | No records leave the device; PSRAM fills; LED slow-blinks |
| USB link drop | Device rewinds to the last ACK and resumes from that offset |
| Device power loss | Unacknowledged PSRAM audio is lost |
| USB reader stalls | Device keeps queueing; reconnect resumes from the last ACK |
| Queue overflow | Current segment ends with `reason 1` |
| XVF I2S firmware absent | No usable I2S clock/data; rate check logs failure |
| VADNet model missing | VADNet init fails; audio task exits with an error |
| XVF I2C unreachable | ASR routing and LED ring retry; capture continues if I2S is up |

## Transport security

USB is the only transport; there is no network stack, authentication, or
encryption layer. Physical access to the USB port grants access to the
microphone stream.

## On-device VAD

VADNet comes from Espressif's ESP-SR component (`espressif/esp-sr` 2.6.2,
`CONFIG_SR_VADN_VADNET1_MEDIUM`). `components/vadnet_bridge/` wraps the ESP-SR
VAD interface, buffers 16 kHz mono audio into the model's expected chunk size,
and returns a speech/non-speech verdict per chunk.

VADNet is a speech/non-speech classifier. It rejects most steady noise, cat/dog
sounds, and instrumental music, but it is not a human-voice or source
classifier. TV, podcasts, other people, and songs with vocals pass as speech.
The bridge logs every `VAD speech` / `VAD silence` transition. A false negative
costs at most one session boundary: the session closes after 60 s of silence and
the next detected speech opens a new one with its own 5 s pre-roll, so nothing
is cut inside an utterance.

## Known limitations

- No persistent local storage; unacknowledged audio lives only in PSRAM.
- USB only; no Wi-Fi, TCP, or discovery.
- The `model` partition and `srmodels.bin` must match the firmware; a missing
  model stops the audio task at boot.
- The XVF3800 must run a matching I2S firmware image.
- A serial monitor or other process holding the USB CDC port must be closed
  before flashing.
- espflash's Windows binary is unsigned and is blocked by Smart App Control;
  flash from WSL or use `esptool`.
