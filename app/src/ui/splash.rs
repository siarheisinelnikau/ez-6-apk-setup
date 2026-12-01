//! The introduction shown before the head unit workspace opens.

use super::{Draw, Left, A, WIDTH};
use crate::canvas::{with_opacity, RasterImage};
use anyhow::Result;

// A wide frame leaves room for a readable title and keeps both the car and laptop in view.
const PHOTO: A = A::new(0., 0., WIDTH as f32, 526.);

pub struct StartupArt {
    scene: RasterImage,
    crop: A,
}

impl StartupArt {
    pub fn load() -> Result<Self> {
        let scene = RasterImage::decode(include_bytes!("../../Assets/StartupNight.jpg"))?;
        let bounds = scene.bounds();
        let scale = (PHOTO.w / bounds.w).max(PHOTO.h / bounds.h);
        let (width, height) = (PHOTO.w / scale, PHOTO.h / scale);
        let crop = A::new(
            (bounds.w - width) / 2.,
            (bounds.h - height) / 2.,
            width,
            height,
        );
        Ok(Self { scene, crop })
    }
}

impl Draw<'_> {
    pub(super) fn splash(&mut self, progress: f32, art: Option<&StartupArt>) {
        let palette = self.palette;
        if let Some(art) = art {
            self.canvas.raster(&art.scene, art.crop, PHOTO);
            let fade = 72.;
            self.canvas.gradient_panel(
                A::new(0., PHOTO.bottom() - fade, PHOTO.w, fade),
                0.,
                with_opacity(palette.window, 0.),
                palette.window,
                0,
            );
        } else {
            self.canvas
                .gradient_panel(PHOTO, 0., palette.hero_top, palette.window, 0);
        }

        // The entire introduction is readable on the first frame. Motion is a small lift
        // in the footer and finishes before the transition to the workspace.
        let entrance = progress.clamp(0., 1.);
        let lift = 6. * (1. - entrance).powi(3);
        self.logo(A::new(40., 557. + lift, 60., 60.));
        self.text(
            A::new(116., 547. + lift, 780., 48.),
            "EZ-6 APK Setup",
            36,
            true,
            palette.text,
            Left,
        );
        self.text(
            A::new(116., 596. + lift, 780., 28.),
            self.t(
                "Apps, language & time zone",
                "Приложения, язык и часовой пояс",
            ),
            16,
            false,
            palette.muted,
            Left,
        );
    }
}
