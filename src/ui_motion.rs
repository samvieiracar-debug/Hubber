use super::Section;
use eframe::egui::{self, Margin};

const ENTER_SECONDS: f64 = 0.22;
const MAX_SLIDE: f32 = 18.0;
pub(super) const EXPAND_SECONDS: f32 = 0.16;

#[derive(PartialEq, Eq)]
pub(super) struct Page {
    pub section: Section,
    pub project: Option<String>,
}

#[derive(Default)]
pub(super) struct Transition {
    page: Option<Page>,
    start: Option<f64>,
}

impl Transition {
    pub fn margins(&mut self, ctx: &egui::Context, page: Page, enabled: bool) -> Margin {
        let time = ctx.input(|input| input.time);
        let slide = self.offset(page, enabled, time);
        if slide > 0.0 {
            ctx.request_repaint();
        }
        let x = slide.ceil() as i8;
        let y = (slide / 3.0).ceil() as i8;
        // Keep the content dimensions and scroll extent constant during entry.
        Margin {
            left: 28 + x,
            right: 28 - x,
            top: 25 + y,
            bottom: 25 - y,
        }
    }

    fn offset(&mut self, page: Page, enabled: bool, time: f64) -> f32 {
        if self.page.as_ref() != Some(&page) {
            self.start = self.page.is_some().then_some(time);
            self.page = Some(page);
        }
        if let Some(start) = self.start
            && enabled
            && time < start + ENTER_SECONDS
        {
            let remaining = (1.0 - (time - start) / ENTER_SECONDS).clamp(0.0, 1.0);
            return MAX_SLIDE * (remaining * remaining * remaining) as f32;
        }
        self.start = None;
        0.0
    }
}

#[cfg(windows)]
pub(super) fn system_reduces_motion() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, data: *mut i32, flags: u32) -> i32;
    }
    const GET_CLIENT_AREA_ANIMATION: u32 = 0x1042;
    let mut enabled = 1;
    // The API writes one Windows BOOL to the provided slot.
    let read = unsafe { SystemParametersInfoW(GET_CLIENT_AREA_ANIMATION, 0, &mut enabled, 0) };
    read != 0 && enabled == 0
}

#[cfg(not(windows))]
pub(super) fn system_reduces_motion() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(section: Section) -> Page {
        Page {
            section,
            project: None,
        }
    }

    #[test]
    fn page_slide_runs_once_and_stops_when_motion_is_reduced() {
        let mut slide = Transition::default();
        assert_eq!(slide.offset(page(Section::Hub), true, 0.0), 0.0);
        assert_eq!(slide.offset(page(Section::Settings), true, 1.0), MAX_SLIDE);
        let midway = slide.offset(page(Section::Settings), true, 1.1);
        assert!(midway > 0.0 && midway < MAX_SLIDE);
        assert_eq!(slide.offset(page(Section::Settings), true, 1.3), 0.0);
        assert_eq!(slide.offset(page(Section::Mcp), false, 2.0), 0.0);
        assert_eq!(slide.offset(page(Section::Mcp), true, 2.01), 0.0);
        assert_eq!(slide.offset(page(Section::Hub), true, 2.02), MAX_SLIDE);
    }
}
