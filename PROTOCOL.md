# Serial protocol notes: Michigan Instruments, Inc. test lungs with the PneuView interface

**Unofficial. Not affiliated with, endorsed by, or provided by Michigan Instruments, Inc.**
Not for clinical use.

How the lung's interface talks to a computer, and how PneuView 1.1.6 turns the data
into pressures and volume. We worked this out on one Model 3600i Single Lung, for
interoperability, by recording the serial link and studying how PneuView processes the
data. Other models and firmware versions may differ.

## Link

- RS-232, **19200 baud, 8N1**, no flow control. DTR and RTS aren't used.
- The lung's DB9 is wired like a modem (DCE): it transmits on pin 2, receives on pin 3,
  and uses pin 5 for ground. Use a **straight-through** cable to a standard (DTE)
  USB-serial adapter. A null-modem cable won't work.

## Commands (host → lung)

| Bytes (hex) | Meaning |
| ----------- | ------- |
| `db 02` | start, part 1 |
| `db 00` | start, part 2, sent 100 ms after `db 02`. Streaming begins. |
| `db 01` | stop (one frame already in flight may still arrive) |

The lung doesn't answer commands. It either streams or it doesn't.

## Stream (lung → host)

About 100 frames per second, 12 bytes each:

```
db  h0 l0  h1 l1  h2 l2  h3 l3  h4 l4  ck
```

- `vN = hN · 128 + lN`. Each half is 7 bits, so only `db` and `ck` can have the top bit set.
  The values are 12-bit A/D counts (0–4095).
- `ck = (h0 + l0 + … + h4 + l4) mod 256`. The `db` isn't included.
- Example at rest: `db 04 6d 04 5c 04 5c 00 44 00 45 ba` → `[621, 604, 604, 68, 69]`.
- To resync, look for `db` and check the checksum. PneuView reuses the previous values when
  a checksum fails, and reports an error after 10 bad frames in a row.

### What each value is (Model 3600i Single Lung)

| Value | Sensor on our board | Measures |
| ----- | ------------------- | -------- |
| v0 | MPXV7025DP | proximal (airway) pressure |
| v1 | MPXV7025DP | lung pressure |
| v2 | MPXV7025DP | a third differential sensor, plumbed to a manifold port; PneuView doesn't use it by default |
| v3 | MPX5700DP | the "high pressure port" on the case |
| v4 | — | the 0–10 V user input ("User 3"); floats when nothing is connected |

Each pressure sensor's unplumbed port is its reference side, so pressure applied there
reads as negative.

## Raw counts → units

Integer math, truncating toward zero. Each channel has a zero offset in counts and a
gain from the lung's **check code**: the serial number followed by four numbers, entered
in PneuView (for example `SL01234 40000 40000 28000 2500`, a made-up example). The four
numbers are the gains, in this order:

| Channel | Input | Gain | Formula | Unit |
| ------- | ----- | ---- | ------- | ---- |
| proximal pressure | v0 | 1st | `(v0 − z) · gain / 10000` | 0.01 cmH2O |
| lung pressure | v1 | 2nd | `(v1 − z) · gain / 10000` | 0.01 cmH2O |
| high pressure | v3 | 3rd | `(max(v3, z) − z) · gain / 100000` | 0.1 psi, never negative |
| user input | v4 | 4th | `(v4 − z) · gain / 10000` | 0.01 V |

- A gain of 40000 is 0.04 cmH2O per count. A high-pressure gain of 28000 is 0.028 psi per count.
- PneuView reads lung pressure from v2 instead of v1 in another lung mode, not yet identified.
- **Zero:** each channel's zero is the mean of 10 raw readings, truncated, taken with the
  lung vented to atmosphere (and, for the user input, with its source at 0 V).
- PneuView's display ranges: pressures −20 to 120 cmH2O, high pressure 0 to 100 psi,
  and user input 0 to 10 V.

## Smoothing

Each channel, in the integer units above, then gets:

1. an 8-sample moving average (`sum / 8`, truncating toward zero), then
2. a 4-pole IIR low-pass,
   `y = 0.289459096·x + 1.066022414·y1 − 0.42615142·y2 + 0.075714494·y3 − 0.005044584·y4`.
   That is four cascaded one-pole filters, each with its pole at about 0.2665 (at 100 Hz),
   and unity gain at DC. The filter keeps full floating-point precision internally; its
   output is truncated toward zero, in the same units.

Both stages start from zero when streaming starts, so the first ~20 outputs ramp up.

## Volume: the `.pvl` file

On the Model 3600i Single Lung, the calibration file is named after the serial number
(for example `SL01234.pvl`). It is plain text with 40 numbers, one per line: 10 rows of
4 coefficients. Rows 0–9 are the compliance settings 0.01–0.10 L/cmH2O, in steps of
0.01. With `P` the smoothed lung pressure in cmH2O (the integer channel divided by 100):

```
V (mL) = c0·P + c1·P² + c2·P³ + c3·P⁴      (truncated toward zero to whole mL)
```

There is no constant term: `c0` multiplies `P`. At 0.10 L/cmH2O, a 1 L syringe should
give 10 cmH2O, the manual's calibration check.

## Not covered yet

- Flow (L/min).
- Dual-lung models and their `.pvl` files.
- Which setting makes PneuView read lung pressure from v2.

---

PneuView is a registered trademark of Michigan Instruments, Inc.
