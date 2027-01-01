# Protocol notes

For the Maxwell 2 ANC dongle (`3329:4BA9`), HID usage page `0xFF13`, usage 1, firmware v1.0.5.7.

## Framing

Reports are 62 bytes. Output is `06 <length> <route> <packet>`. Replies are polled with
GET_INPUT_REPORT, ID 7, in the same layout. Length 0 means nothing new, and the bytes after it are stale. Route `80` is
the headset and `00` the dongle. Longer packets are split into chunks of up to 59 bytes.

A packet is `05 5A <length u16> <command u16> <data>`, little-endian, where length counts the command and data.
Replies start with `05 5B`, and later notifications with `05 5D`.

## Settings

| Setting | Read | Write | Values |
|---|---|---|---|
| ANC mode | `2E30`: `02` | `2E30`: `01 v` | 0 on, 1 transparency, 2 off |
| Game/chat | `2C83`: `0b 00` | `2C82`: `0b 00 v` | 0 game, 10 even, 20 chat |
| Sidetone | `2C83`: `07 00` | `2C82`: `07 00 v` | 0 or 1 |
| Sidetone level | `0901`: `2c 00` | `0900`: `2c 00 v` | 0 to the value of key `2d` (31) |
| Mic volume | `0901`: `35 00` | `0900`: `35 00 v` | 0–15 |
| Mic noise filter | `0901`: `24 00` | `0900`: `24 00 v` | 0 off, 1 low, 2 high |
| Announcement volume | `0901`: `20 00` | `0900`: `20 00 v` | 0–15 |
| Auto power-off | `2C83`: `01 00` | `2C82`: `01 00`, then `on 00 seconds(u16)` twice | off sends zeros |
| Mic muted | `0901`: `22 00` | | `00` muted, `ff` not |
| Battery | `0CD6`: `00` | | percent, in the notification |
| Firmware | `1C07`: `00` | | text, in the notification |

- Writing the sidetone level also switches sidetone on.
- Reads can lag an acknowledged write by up to about 0.2 s.
- Mic volume did not change while the mic was idle.

## Head tracking

`0900`: `2e 00 v` switches the stream, where `80` is on and `00` off. Samples arrive as
input report `0A`, read normally and not polled: w, x, y, z as 32-bit floats.

## EQ, command `2E30`

| Operation | Data |
|---|---|
| Read active slot | `0d` |
| Select slot | `0c slot` |
| Read a slot | `32 slot 0a`, returns ten 14-byte records: band, type, Hz, Q, gain |
| Write a band | `0b slot band type`, then Hz, gain, Q |

Numbers are 32-bit floats. **Read and write order Q and gain differently.** Slots 0–5 are built in and 6–9 are
EQ 1–4. Types are 1 unused, 4 low shelf, 5 high shelf and 6 peak. The shelf names are deduced from the built-in
presets and confirmed by ear, not measured. Never ask for more than ten bands.
