use esp_hal::{
    i2c::master::{I2c, Error as I2CError}
};
use core::fmt::{self, Write};


const ADDR: u8 = 0x3C;
const W: usize = 128;
const H: usize = 64;

// 5x7 font, 5 kolommen per teken, bit 0 = bovenste rij.
// Bevat spatie (index 0) en a-z (index 1..=26).
const FONT: [[u8; 5]; 27] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x20, 0x54, 0x54, 0x54, 0x78], // a
    [0x7F, 0x48, 0x44, 0x44, 0x38], // b
    [0x38, 0x44, 0x44, 0x44, 0x20], // c
    [0x38, 0x44, 0x44, 0x48, 0x7F], // d
    [0x38, 0x54, 0x54, 0x54, 0x18], // e
    [0x08, 0x7E, 0x09, 0x01, 0x02], // f
    [0x08, 0x14, 0x54, 0x54, 0x3C], // g
    [0x7F, 0x08, 0x04, 0x04, 0x78], // h
    [0x00, 0x44, 0x7D, 0x40, 0x00], // i
    [0x20, 0x40, 0x44, 0x3D, 0x00], // j
    [0x7F, 0x10, 0x28, 0x44, 0x00], // k
    [0x00, 0x41, 0x7F, 0x40, 0x00], // l
    [0x7C, 0x04, 0x18, 0x04, 0x78], // m
    [0x7C, 0x08, 0x04, 0x04, 0x78], // n
    [0x38, 0x44, 0x44, 0x44, 0x38], // o
    [0x7C, 0x14, 0x14, 0x14, 0x08], // p
    [0x08, 0x14, 0x14, 0x18, 0x7C], // q
    [0x7C, 0x08, 0x04, 0x04, 0x08], // r
    [0x48, 0x54, 0x54, 0x54, 0x20], // s
    [0x04, 0x3F, 0x44, 0x40, 0x20], // t
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // u
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // v
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // w
    [0x44, 0x28, 0x10, 0x28, 0x44], // x
    [0x0C, 0x50, 0x50, 0x50, 0x3C], // y
    [0x44, 0x64, 0x54, 0x4C, 0x44], // z
];
static DIGITS: [[u8; 5]; 10] = [
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // 0
    [0x00, 0x42, 0x7F, 0x40, 0x00], // 1
    [0x72, 0x49, 0x49, 0x49, 0x46], // 2
    [0x21, 0x41, 0x49, 0x4D, 0x33], // 3
    [0x18, 0x14, 0x12, 0x7F, 0x10], // 4
    [0x27, 0x45, 0x45, 0x45, 0x39], // 5
    [0x3C, 0x4A, 0x49, 0x49, 0x31], // 6
    [0x41, 0x21, 0x11, 0x09, 0x07], // 7
    [0x36, 0x49, 0x49, 0x49, 0x36], // 8
    [0x46, 0x49, 0x49, 0x29, 0x1E], // 9
];
static DOT: [u8; 5] = [0x00, 0x60, 0x60, 0x00, 0x00];
static MINUS: [u8; 5] = [0x08, 0x08, 0x08, 0x08, 0x08];
static DEGREE: [u8; 5] = [0x00, 0x06, 0x09, 0x09, 0x06];
static CAP_C: [u8; 5] = [0x3E, 0x41, 0x41, 0x41, 0x22];
static COLON: [u8; 5] = [0x00, 0x36, 0x36, 0x00, 0x00];
static PERCENT: [u8; 5] = [0x23, 0x13, 0x08, 0x64, 0x62];

fn glyph(c: char) -> &'static [u8; 5] {
    match c {
        'C' => &CAP_C,
        'a'..='z' => &FONT[(c as u8 - b'a' + 1) as usize],
        'A'..='Z' => &FONT[(c as u8 - b'A' + 1) as usize],
        '0'..='9' => &DIGITS[(c as u8 - b'0') as usize],
        '.' => &DOT,
        '-' => &MINUS,
        '°' => &DEGREE,
        ':' => &COLON,
        '%' => &PERCENT,
        _ => &FONT[0],
    }
}

struct TextWriter<'a, 'b> {
    oled: &'a mut Oled<'b>,
    x: usize,
    y: usize,
    scale: f32,
    n: usize, // aantal tekens dat al getekend is
}

impl fmt::Write for TextWriter<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            // positie uit n * step berekenen voorkomt oplopende afrondingsfouten
            let cx = self.x + (self.n as f32 * 6.0 * self.scale) as usize;
            self.oled.draw_char(cx, self.y, c, self.scale);
            self.n += 1;
        }
        Ok(())
    }
}

pub struct Oled<'a> {
    i2c: I2c<'a, esp_hal::Blocking>,
    // byte 0 is de control byte 0x40, daarna 128*64/8 = 1024 bytes pixeldata
    buf: [u8; 1 + W * H / 8],
}

impl<'a> Oled<'a> {
    pub fn new(i2c: I2c<'a, esp_hal::Blocking>) -> Self {
        let mut buf = [0u8; 1 + W * H / 8];
        buf[0] = 0x40;
        Self { i2c, buf }
    }

    /// Stuurt commando's gebundeld: control byte 0x00 gevolgd door max. 32 commandobytes.
    fn cmds(&mut self, cmds: &[u8]) -> Result<(), I2CError> {
        let mut tmp = [0u8; 33];
        tmp[0] = 0x00;
        for chunk in cmds.chunks(32) {
            tmp[1..1 + chunk.len()].copy_from_slice(chunk);
            self.i2c.write(ADDR, &tmp[..1 + chunk.len()])?;
        }
        Ok(())
    }

    pub fn init(&mut self) -> Result<(), I2CError> {
        self.cmds(&[
            0xAE,       // display uit
            0xD5, 0x80, // clock divide
            0xA8, 0x3F, // multiplex 64 rijen
            0xD3, 0x00, // display offset
            0x40,       // start line 0
            0x8D, 0x14, // charge pump aan
            0x20, 0x00, // horizontale adresseringsmodus
            0xA1,       // segment remap
            0xC8,       // COM scan richting omgekeerd
            0xDA, 0x12, // COM pins
            0x81, 0xCF, // contrast
            0xD9, 0xF1, // pre-charge
            0xDB, 0x40, // VCOMH
            0xA4,       // volg RAM-inhoud
            0xA6,       // normaal (niet geinverteerd)
            0xAF,       // display aan
        ])
    }

    pub fn clear(&mut self) {
        self.buf[1..].fill(0);
    }

    fn set_pixel(&mut self, x: usize, y: usize, on: bool) {
        if x >= W || y >= H {
            return;
        }
        let idx = 1 + x + (y / 8) * W;
        let bit = 1 << (y % 8);
        if on {
            self.buf[idx] |= bit;
        } else {
            self.buf[idx] &= !bit;
        }
    }

    /// `scale` is een f32: 1.0 = 5x7 pixels, 1.5 = 7x10, 2.0 = 10x14, ...
    fn draw_char(&mut self, x: usize, y: usize, c: char, scale: f32) {
        let g = glyph(c);
        let out_w = (5.0 * scale) as usize;
        let out_h = (7.0 * scale) as usize;

        for dx in 0..out_w {
            let col = (dx as f32 / scale) as usize; // bijbehorende fontkolom
            if col >= 5 {
                continue;
            }
            for dy in 0..out_h {
                let row = (dy as f32 / scale) as usize; // bijbehorende fontrij
                if row < 7 && g[col] & (1 << row) != 0 {
                    self.set_pixel(x + dx, y + dy, true);
                }
            }
        }
    }

    /// Tekent een string; elk teken is 5 pixels breed + 1 pixel ruimte.
    pub fn draw_text(&mut self, x: usize, y: usize, scale: f32, args: fmt::Arguments) {
        let mut w = TextWriter { oled: self, x, y, scale, n: 0 };
        let _ = w.write_fmt(args);
    }

    /// Tekent alleen als `visible` true is. Knipperen = de aanroeper wisselt `visible`.
    pub fn draw_text_if(
        &mut self,
        visible: bool,
        x: usize,
        y: usize,
        scale: f32,
        args: fmt::Arguments,
    ) {
        if visible {
            self.draw_text(x, y, scale, args);
        }
    }

    /// Zendt de framebuffer naar het scherm. Logt niet zelf: de aanroeper beslist.
    pub fn flush(&mut self) -> Result<(), I2CError> {
        self.cmds(&[0x21, 0, (W - 1) as u8, 0x22, 0, (H / 8 - 1) as u8])?;
        self.i2c.write(ADDR, &self.buf)
    }
}
