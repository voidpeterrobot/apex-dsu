use crate::{
    model::*,
    window::{BUTTONS, HEIGHT, WIDTH},
};
use apex_control::Source;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
    },
    core::w,
};

// Colors use RGB notation. GDI expects COLORREF with the blue byte first.
const NAVY: u32 = 0x132537;
const INK: u32 = 0x192c40;
const GRAY: u32 = 0x53677b;
const BG: u32 = 0xf0f4f8;
const WHITE: u32 = 0xffffff;
const TEAL: u32 = 0x04766b;
const BLUE: u32 = 0x235fc1;

fn color(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

struct Canvas(HDC);

impl Canvas {
    fn rect(&self, x: i32, y: i32, width: i32, height: i32, rgb: u32) {
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        // SAFETY: the brush is not selected into the DC and can be released immediately.
        unsafe {
            let brush = CreateSolidBrush(color(rgb));
            FillRect(self.0, &rect, brush);
            DeleteObject(brush);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        x: i32,
        y: i32,
        width: i32,
        text: &str,
        size: i32,
        bold: bool,
        rgb: u32,
        align: u32,
    ) {
        let mut r = RECT {
            left: x,
            top: y - 18,
            right: x + width,
            bottom: y + 18,
        };
        let chars: Vec<_> = text.encode_utf16().collect();
        // SAFETY: length is explicit. Restore the previous font before deletion.
        unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                w!("Segoe UI"),
            );
            let old = SelectObject(self.0, font);
            SetTextColor(self.0, color(rgb));
            SetBkMode(self.0, TRANSPARENT as i32);
            DrawTextW(
                self.0,
                chars.as_ptr(),
                chars.len() as i32,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
            );
            SelectObject(self.0, old);
            DeleteObject(font);
        }
    }

    fn sensors(&self, p: &Panel, gyro: bool) {
        let (x, hue, heading, units, names, scale) = if gyro {
            (24, BLUE, "Gyroscope", "°/s", ["Pitch", "Yaw", "Roll"], 250.)
        } else {
            (340, TEAL, "Accelerometer", "g", ["X", "Y", "Z"], 1.5)
        };
        self.rect(x, 187, 300, 205, WHITE);
        self.rect(x, 187, 300, 3, hue);
        self.text(x + 18, 217, 215, heading, 19, true, INK, DT_LEFT);
        self.text(x + 233, 217, 49, units, 15, true, GRAY, DT_RIGHT);
        for (i, name) in names.iter().enumerate() {
            let y = 258 + 47 * i as i32;
            self.text(x + 18, y, 58, name, 15, false, GRAY, DT_LEFT);
            let mid = x + 138;
            self.rect(mid - 66, y - 3, 132, 6, 0xe3eaf0);
            self.rect(mid - 1, y - 7, 2, 14, 0xa1b3c6);
            let label = if let Some(data) = p.motion {
                let raw = if gyro {
                    data.gyro_dps[i]
                } else {
                    data.accel_g[i]
                };
                let delta = ((raw / scale).clamp(-1., 1.) * 66.).round() as i32;
                if delta != 0 {
                    self.rect(mid + delta.min(0), y - 4, delta.abs(), 8, hue);
                }
                let v = if raw.abs() < 0.0005 { 0. } else { raw };
                if gyro {
                    format!("{v:.1}")
                } else {
                    format!("{v:.3}")
                }
            } else {
                "—".into()
            };
            self.text(x + 207, y, 75, &label, 16, true, INK, DT_RIGHT);
        }
    }

    fn content(&self, p: &Panel) {
        self.rect(0, 0, WIDTH, HEIGHT, BG);
        self.rect(0, 0, WIDTH, 82, NAVY);
        for (i, h) in [9, 21, 35, 15, 26, 11].into_iter().enumerate() {
            self.rect(25 + i as i32 * 6, 41 - h / 2, 4, h, 0x6be4c7);
        }
        self.text(78, 30, 345, "Apex DSU", 25, true, WHITE, DT_LEFT);
        self.text(
            79,
            57,
            390,
            "Cemuhook UDP     127.0.0.1:26760",
            14,
            false,
            0xc1d4e5,
            DT_LEFT,
        );
        let (state, light) = if p.busy() {
            ("Updating", 0xffca78)
        } else if p.motion.is_some() {
            ("Streaming", 0x6be4c7)
        } else if p.running {
            ("Waiting", 0xffca78)
        } else {
            ("Stopped", 0xc1d4e5)
        };
        self.rect(510, 23, 130, 36, 0x263c51);
        self.rect(524, 37, 8, 8, light);
        self.text(543, 41, 93, state, 15, true, light, DT_LEFT);
        self.text(24, 105, 286, "INPUT SOURCE", 13, true, GRAY, DT_LEFT);
        self.text(352, 105, 284, "DSU OUTPUT", 13, true, GRAY, DT_LEFT);
        self.sensors(p, true);
        self.sensors(p, false);

        let summary = if let Some(msg) = p.error.as_ref() {
            msg.clone()
        } else if !p.running {
            "Ready to start".into()
        } else if let Some(hz) = p.hz {
            format!("Slot 0 connected   /   {hz:.0} Hz")
        } else if p.motion.is_some() {
            "Slot 0 connected".into()
        } else if p.mode.source == Source::Live {
            "Waiting for Apex motion".into()
        } else {
            "Waiting for motion data".into()
        };
        let detail = if p.error.is_some() {
            "%LOCALAPPDATA%\\ApexDSU\\service-26760.log"
        } else if p.running && p.mode.source == Source::Live && p.motion.is_none() {
            "Apex 4 requires DInput mode and gyro enabled."
        } else if p.running {
            "Closing this window keeps the service running."
        } else if p.mode.source == Source::Simulation {
            "Try a motion stream without a controller."
        } else {
            "Apex 4, 5 or 6 Pro via USB or 2.4 GHz receiver."
        };
        self.text(
            24,
            425,
            425,
            &summary,
            16,
            true,
            if p.error.is_some() { 0xaa3344 } else { INK },
            DT_LEFT,
        );
        self.text(24, 449, 425, detail, 14, false, GRAY, DT_LEFT);
    }
}

pub fn paint(hwnd: HWND, p: &Panel) {
    // SAFETY: the window belongs to this GUI thread. All temporary GDI
    // resources are released before the paint cycle ends.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mem = CreateCompatibleDC(dc);
        let image = CreateCompatibleBitmap(dc, WIDTH, HEIGHT);
        let old = SelectObject(mem, image);
        Canvas(mem).content(p);
        BitBlt(dc, 0, 0, WIDTH, HEIGHT, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(image);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

pub fn button(item: &DRAWITEMSTRUCT, p: &Panel) {
    let Some(&(id, mut name, _, _, width)) = BUTTONS.iter().find(|b| b.0 == item.CtlID) else {
        return;
    };
    let active = match id {
        LIVE => p.mode.source == Source::Live,
        SIM => p.mode.source != Source::Live,
        MOTION => !p.mode.full_pad,
        PAD => p.mode.full_pad,
        _ => true,
    };
    let height = if id == POWER { 46 } else { 40 };
    if id == POWER {
        name = p.label();
    }
    if id == SIM && p.mode.source == Source::Replay {
        name = "Replay";
    }
    let (bg, fg, line) = if id == POWER {
        if p.running {
            (0xffe8e9, 0x992c3a, 0xe9a8b2)
        } else {
            (TEAL, WHITE, TEAL)
        }
    } else if active {
        (0xe1edff, 0x16468e, BLUE)
    } else {
        (WHITE, if p.running { 0x8696a6 } else { GRAY }, 0xcbd7e2)
    };
    let dc = Canvas(item.hDC);
    dc.rect(0, 0, width, height, line);
    dc.rect(
        1,
        1,
        width - 2,
        height - 2,
        if item.itemState & ODS_SELECTED != 0 {
            0xb9d0de
        } else {
            bg
        },
    );
    dc.text(0, height / 2, width, name, 16, active, fg, DT_CENTER);
    if item.itemState & ODS_FOCUS != 0 {
        // SAFETY: DRAWITEMSTRUCT owns a valid DC for this notification.
        unsafe {
            DrawFocusRect(
                item.hDC,
                &RECT {
                    left: 4,
                    top: 4,
                    right: width - 4,
                    bottom: height - 4,
                },
            );
        }
    }
}
