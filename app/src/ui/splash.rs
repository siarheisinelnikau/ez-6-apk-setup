//! The animated night scene shown before the workspace opens.

use super::{Center, Draw, A, HEIGHT, WIDTH};
use crate::canvas::{rgb, with_opacity, Canvas, RasterImage};
use anyhow::Result;

const NIGHT: u32 = rgb(0x04080f);

pub struct StartupArt {
    scene: RasterImage,
    fog: RasterImage,
}

impl StartupArt {
    pub fn load() -> Result<Self> {
        Ok(Self {
            scene: RasterImage::decode(include_bytes!("../../Assets/StartupNight.jpg"))?,
            fog: RasterImage::decode(include_bytes!("../../Assets/StartupFog.png"))?,
        })
    }
}

fn ease(time: f32, start: f32, end: f32) -> f32 {
    let point = ((time - start) / (end - start)).clamp(0., 1.);
    point * point * (3. - 2. * point)
}

fn pulse(phase: f32) -> f32 {
    4. * phase * (1. - phase)
}

struct Framing {
    source: A,
    viewport: A,
}

impl Framing {
    fn new(image: &RasterImage, viewport: A, time: f32) -> Self {
        let dimensions = image.bounds();
        let zoom = 1. + 0.028 * ease(time, 0., 1.);
        let scale = (viewport.w / dimensions.w).max(viewport.h / dimensions.h) * zoom;
        let width = viewport.w / scale;
        let height = viewport.h / scale;
        Self {
            source: A::new(
                (dimensions.w - width) * 0.41,
                (dimensions.h - height) * 0.44,
                width,
                height,
            ),
            viewport,
        }
    }

    fn place(&self, native: A) -> A {
        let scale = self.viewport.w / self.source.w;
        A::new(
            self.viewport.x + (native.x - self.source.x) * scale,
            self.viewport.y + (native.y - self.source.y) * scale,
            native.w * scale,
            native.h * scale,
        )
    }
}

fn light_scene(canvas: &Canvas, frame: &Framing, time: f32) {
    let shadow = rgb(0x080e17);
    let cool = rgb(0x8ed6ff);
    let warm = rgb(0xffdcac);

    // Light and shadow stay anchored to the photograph as the camera moves.
    let screen = ease(time, 0.06, 0.26);
    canvas.glow(
        frame.place(A::new(86., 465., 200., 143.)),
        with_opacity(shadow, 0.70 * (1. - screen)),
    );
    canvas.glow(
        frame.place(A::new(109., 477., 164., 112.)),
        with_opacity(cool, 0.48 * screen * (1. - 0.46 * ease(time, 0.35, 0.63))),
    );

    let travel = ease(time, 0.21, 0.58);
    canvas.glow(
        frame.place(A::new(115. + 513. * travel, 661. - 34. * travel, 265., 82.)),
        with_opacity(cool, 0.41 * pulse(travel)),
    );

    let ignition = ease(time, 0.38, 0.54);
    let headlights = ignition * (1. - 0.49 * ease(time, 0.65, 0.92));
    for (lens, halo) in [
        (A::new(319., 387., 105., 78.), A::new(324., 384., 108., 87.)),
        (
            A::new(596., 364., 292., 111.),
            A::new(598., 358., 299., 121.),
        ),
    ] {
        canvas.glow(
            frame.place(lens),
            with_opacity(shadow, 0.78 * (1. - ignition)),
        );
        canvas.glow(frame.place(halo), with_opacity(cool, 0.44 * headlights));
    }
    canvas.glow(
        frame.place(A::new(335., 610., 650., 127.)),
        with_opacity(cool, 0.29 * headlights),
    );

    let hood = ease(time, 0.46, 0.81);
    canvas.glow(
        frame.place(A::new(343. + 427. * hood, 368. - 61. * hood, 188., 38.)),
        with_opacity(warm, 0.46 * pulse(hood)),
    );
    let roof = ease(time, 0.56, 0.92);
    canvas.glow(
        frame.place(A::new(709. + 423. * roof, 239. - 70. * roof, 207., 43.)),
        with_opacity(warm, 0.39 * pulse(roof)),
    );
}

fn draw_fog(canvas: &Canvas, fog: &RasterImage, time: f32, viewport: A) {
    let bounds = fog.bounds();
    let source = A::new(0., bounds.h * 0.48, bounds.w, bounds.h * 0.49);
    let front = ease(time, 0.08, 0.87);
    let back = ease(time, 0., 1.);
    canvas.raster(
        fog,
        source,
        A::new(
            -185. + 68. * back,
            380. - 12. * time,
            viewport.w + 264.,
            124.,
        ),
        Some(0.15 + 0.10 * ease(time, 0.42, 0.69)),
    );
    canvas.raster(
        fog,
        source,
        A::new(
            -322. + 192. * front,
            468. - 10. * pulse(front) - 5. * time,
            viewport.w + 412.,
            153.,
        ),
        Some(0.31 + 0.21 * pulse(front)),
    );
}

impl Draw<'_> {
    pub(super) fn open_splash(&self, time: f32) {
        if time <= 0. {
            self.canvas.clear(NIGHT);
            return;
        }
        let reveal = ease(time, 0., 0.32);
        if reveal >= 1. {
            return;
        }
        let viewport = A::new(0., 0., WIDTH as f32, HEIGHT as f32);
        let x = 149. + 345. * reveal;
        let y = 418. - 83. * reveal;
        let width = 65. + 2_170. * reveal;
        let height = 33. + 1_550. * reveal;
        self.canvas.aperture(
            viewport,
            A::new(x - width * 0.5, y - height * 0.5, width, height),
            with_opacity(NIGHT, 1. - reveal),
        );
    }

    pub(super) fn splash(&mut self, progress: f32, art: Option<&StartupArt>) {
        let time = progress.clamp(0., 1.);
        if time == 0. {
            return;
        }
        let viewport = A::new(0., 0., WIDTH as f32, HEIGHT as f32);
        let palette = self.palette;
        if let Some(art) = art {
            let frame = Framing::new(&art.scene, viewport, time);
            self.canvas.raster(&art.scene, frame.source, viewport, None);
            self.canvas.panel(
                viewport,
                0.,
                with_opacity(rgb(0x030810), 0.69 * (1. - ease(time, 0., 0.46))),
                None,
            );
            light_scene(self.canvas, &frame, time);
            draw_fog(self.canvas, &art.fog, time, viewport);
        } else {
            self.canvas.gradient_panel(
                viewport,
                0.,
                palette.hero_top,
                palette.window,
                palette.window,
            );
        }

        self.canvas.gradient_panel(
            A::new(0., 442., viewport.w, viewport.h - 442.),
            0.,
            with_opacity(rgb(0x050910), 0.),
            with_opacity(rgb(0x050910), 0.76),
            0,
        );
        let title = ease(time, 0.18, 0.54);
        let offset = 9. * (1. - title);
        self.text(
            A::new(0., 515. + offset, viewport.w, 57.),
            "EZ-6 APK Setup",
            42,
            true,
            with_opacity(palette.text, title),
            Center,
        );
        let subtitle = ease(time, 0.33, 0.65);
        self.text(
            A::new(0., 575. + 6. * (1. - subtitle), viewport.w, 29.),
            self.t(
                "Apps, language & time zone",
                "Приложения, язык и часовой пояс",
            ),
            15,
            false,
            with_opacity(palette.muted, subtitle),
            Center,
        );
    }
}
