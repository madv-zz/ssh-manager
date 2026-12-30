use crate::Error;

/// A part of the screen, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// The remote screen: rows of `width` pixels of four bytes, red, green, blue
/// and an alpha that is always opaque.
#[derive(Debug)]
pub struct Framebuffer {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl Framebuffer {
    pub(crate) fn new(width: u16, height: u16, max_pixels: usize) -> Result<Self, Error> {
        let count = usize::from(width) * usize::from(height);
        if count > max_pixels.min(crate::MAX_PIXELS) {
            return Err(Error::TooLarge);
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count * 4)
            .map_err(|_| Error::TooLarge)?;
        pixels.resize(count * 4, 0);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 0xff;
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    /// RGBA, row after row from the top.
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }

    /// Refuse a rectangle that does not lie on the screen.
    pub(crate) fn check(&self, rect: Rect) -> Result<(), Error> {
        let inside = u32::from(rect.x) + u32::from(rect.width) <= u32::from(self.width)
            && u32::from(rect.y) + u32::from(rect.height) <= u32::from(self.height);
        if inside {
            Ok(())
        } else {
            Err(Error::Protocol("rectangle outside the screen"))
        }
    }

    fn offset(&self, x: u16, y: usize) -> usize {
        (y * usize::from(self.width) + usize::from(x)) * 4
    }

    /// The bytes of one row of a rectangle that was checked.
    pub(crate) fn row(&mut self, rect: Rect, row: u16) -> &mut [u8] {
        let start = self.offset(rect.x, usize::from(rect.y) + usize::from(row));
        &mut self.pixels[start..start + usize::from(rect.width) * 4]
    }

    /// Move the pixels at `from_x`, `from_y` to `to`; the two may overlap.
    pub(crate) fn copy(&mut self, to: Rect, from_x: u16, from_y: u16) -> Result<(), Error> {
        let from = Rect {
            x: from_x,
            y: from_y,
            ..to
        };
        self.check(to)?;
        self.check(from)?;
        // Nothing to move, however many rows the server says it has.
        if to.width == 0 {
            return Ok(());
        }
        let length = usize::from(to.width) * 4;
        for i in 0..to.height {
            // Moving down starts at the bottom, so no row is read after it was
            // written over.
            let row = if to.y > from.y { to.height - 1 - i } else { i };
            let source = self.offset(from.x, usize::from(from.y) + usize::from(row));
            let target = self.offset(to.x, usize::from(to.y) + usize::from(row));
            self.pixels.copy_within(source..source + length, target);
        }
        Ok(())
    }
}
