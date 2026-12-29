//! The computer's pairing code, including the white margin a camera needs.

use rune::{Color, El, Shape, canvas};

const QUIET: usize = 4;

pub struct Matrix(qrcode::QrCode);

impl Matrix {
    pub fn encode(payload: &str) -> Option<Self> {
        qrcode::QrCode::new(payload.as_bytes()).ok().map(Self)
    }

    pub fn side(&self) -> usize {
        self.0.width() + 2 * QUIET
    }

    pub fn dark_modules(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let width = self.0.width();
        (0..width).flat_map(move |y| {
            (0..width).filter_map(move |x| {
                (self.0[(x, y)] == qrcode::Color::Dark)
                    .then_some((x + QUIET, y + QUIET))
            })
        })
    }

    pub fn render(&self, available: f32) -> Option<El> {
        let modules = self.side() as f32;
        let cell = (available / modules).floor();
        if cell < 1.0 || !cell.is_finite() {
            return None;
        }
        let side = modules * cell;
        let mut shape = Shape::new().rect([0., 0., side, side], Color::WHITE);
        for (x, y) in self.dark_modules() {
            shape = shape.rect(
                [x as f32 * cell, y as f32 * cell, cell, cell],
                Color::BLACK,
            );
        }
        Some(canvas(shape).size(side, side).label("QR code"))
    }
}
