use gpui::{App, BoxShadow, Global, Hsla, Rgba, point, px, rgb, rgba};
use tusk_php::Kind;

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    pub bg: Hsla,
    pub bg2: Hsla,
    pub bg3: Hsla,
    pub bg4: Hsla,
    pub line: Hsla,
    pub line2: Hsla,
    pub tx: Hsla,
    pub tx2: Hsla,
    pub tx3: Hsla,
    pub ac: Hsla,
    pub ac2: Hsla,
    pub acw: Hsla,
    pub ac_tx: Hsla,
    pub ok: Hsla,
    pub okw: Hsla,
    pub warn: Hsla,
    pub warnw: Hsla,
    pub err: Hsla,
    pub errw: Hsla,
    pub info: Hsla,
    pub infow: Hsla,
    pub sel: Hsla,
    pub curl: Hsla,
    pub scrim: Hsla,
    pub kw: Hsla,
    pub ty: Hsla,
    pub fn_: Hsla,
    pub va: Hsla,
    pub st: Hsla,
    pub nu: Hsla,
    pub cm: Hsla,
    pub dt: Hsla,
    pub pr: Hsla,
    pub pu: Hsla,
    pub tg: Hsla,
    shadow_color: Hsla,
    ring_color: Hsla,
}

impl Global for Theme {}

fn c(v: u32) -> Hsla {
    let r: Rgba = rgb(v);
    r.into()
}

fn ca(v: u32) -> Hsla {
    let r: Rgba = rgba(v);
    r.into()
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: c(0x0F1115),
            bg2: c(0x14171C),
            bg3: c(0x1B1E24),
            bg4: c(0x232730),
            line: c(0x252930),
            line2: c(0x343943),
            tx: c(0xDADDE2),
            tx2: c(0xA0A6B0),
            tx3: c(0x868D97),
            ac: c(0x9B8CFF),
            ac2: c(0xB4A9FF),
            acw: ca(0x9B8CFF24),
            ac_tx: c(0x121019),
            ok: c(0x6CCB8A),
            okw: ca(0x6CCB8A24),
            warn: c(0xE9B65C),
            warnw: ca(0xE9B65C24),
            err: c(0xF27D7D),
            errw: ca(0xF27D7D21),
            info: c(0x6CB6F0),
            infow: ca(0x6CB6F024),
            sel: ca(0x9B8CFF42),
            curl: ca(0xFFFFFF09),
            scrim: ca(0x06070A8C),
            kw: c(0xC3A6FF),
            ty: c(0xE7C47E),
            fn_: c(0x86B3FF),
            va: c(0x8FD0E8),
            st: c(0xA4D18F),
            nu: c(0xF2A774),
            cm: c(0x7F8792),
            dt: c(0xE295CF),
            pr: c(0xC5CFDB),
            pu: c(0x959CA7),
            tg: c(0xF29E8E),
            shadow_color: ca(0x00000073),
            ring_color: c(0x2C3038),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg: c(0xFFFFFF),
            bg2: c(0xF6F6F4),
            bg3: c(0xFFFFFF),
            bg4: c(0xECECE9),
            line: c(0xE7E7E3),
            line2: c(0xD5D5D0),
            tx: c(0x1C1E22),
            tx2: c(0x545A64),
            tx3: c(0x676D77),
            ac: c(0x5B4FD9),
            ac2: c(0x4B3FC4),
            acw: ca(0x5B4FD91A),
            ac_tx: c(0xFFFFFF),
            ok: c(0x1E7F46),
            okw: ca(0x1E7F461A),
            warn: c(0x8F5B00),
            warnw: ca(0xB070001F),
            err: c(0xC2352A),
            errw: ca(0xC2352A17),
            info: c(0x1F6AC0),
            infow: ca(0x1F6AC01A),
            sel: ca(0x5B4FD92B),
            curl: ca(0x00000007),
            scrim: ca(0x1E1E2847),
            kw: c(0x6F35D8),
            ty: c(0x8A5A00),
            fn_: c(0x1E5CC8),
            va: c(0x0A6A8A),
            st: c(0x2B7A30),
            nu: c(0xB0500E),
            cm: c(0x6E737C),
            dt: c(0xA3307F),
            pr: c(0x3B4A5E),
            pu: c(0x5D636D),
            tg: c(0xB4372A),
            shadow_color: ca(0x14141E24),
            ring_color: c(0xDCDCD7),
        }
    }

    pub fn shadow(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow { color: self.shadow_color, offset: point(px(0.), px(12.)), blur_radius: px(32.), spread_radius: px(0.), inset: false },
            BoxShadow { color: self.ring_color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: false },
        ]
    }

    pub fn syntax(&self, k: Kind) -> Hsla {
        match k {
            Kind::Keyword => self.kw,
            Kind::Type => self.ty,
            Kind::Function => self.fn_,
            Kind::Variable => self.va,
            Kind::String => self.st,
            Kind::Number => self.nu,
            Kind::Comment => self.cm,
            Kind::DocTag => self.dt,
            Kind::Property => self.pr,
            Kind::Punctuation => self.pu,
            Kind::Text => self.tx,
            Kind::Tag => self.tg,
            Kind::Constant => self.nu,
        }
    }

    pub fn file_color(&self, name: &str, is_dir: bool) -> Hsla {
        if is_dir {
            return self.tx3;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("test.php") {
            self.ok
        } else if lower.ends_with(".blade.php") {
            self.tg
        } else if lower.ends_with(".php") {
            self.kw
        } else if lower.ends_with(".json") || lower.ends_with(".lock") {
            self.nu
        } else if lower.starts_with(".env") {
            self.warn
        } else if lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".neon") || lower.ends_with(".xml") {
            self.st
        } else if lower.ends_with(".js") || lower.ends_with(".ts") || lower.ends_with(".vue") || lower.ends_with(".jsx") || lower.ends_with(".tsx") {
            self.ty
        } else if lower.ends_with(".css") || lower.ends_with(".scss") {
            self.fn_
        } else if lower.ends_with(".sql") {
            self.va
        } else {
            self.tx3
        }
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";
