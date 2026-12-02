use eframe::egui::Color32;
use std::cell::Cell;

thread_local! { static DARK: Cell<bool> = const { Cell::new(false) }; }
pub(super) fn set_dark(value: bool) {
    DARK.set(value);
}
pub(super) fn is_dark() -> bool {
    DARK.get()
}
pub(super) fn tone(light: (u8, u8, u8), dark: (u8, u8, u8)) -> Color32 {
    let (r, g, b) = if is_dark() { dark } else { light };
    Color32::from_rgb(r, g, b)
}
pub(super) fn surface() -> Color32 {
    tone((255, 255, 255), (31, 43, 61))
}
pub(super) fn ink() -> Color32 {
    tone((22, 32, 52), (232, 238, 248))
}
pub(super) fn secondary() -> Color32 {
    tone((79, 95, 120), (171, 186, 209))
}
pub(super) fn border() -> Color32 {
    tone((219, 228, 239), (59, 75, 98))
}
pub(super) fn accent_blue() -> Color32 {
    tone((41, 75, 218), (156, 177, 255))
}
pub(super) fn canvas() -> Color32 {
    tone((242, 245, 250), (19, 27, 41))
}
pub(super) fn danger() -> Color32 {
    tone((166, 45, 57), (255, 157, 168))
}
pub(super) fn positive() -> Color32 {
    tone((24, 112, 82), (126, 220, 178))
}
pub(super) fn soft() -> Color32 {
    tone((241, 245, 251), (38, 51, 70))
}
pub(super) fn soft_green() -> Color32 {
    tone((228, 246, 237), (29, 63, 54))
}
pub(super) fn column_fill() -> Color32 {
    tone((234, 239, 247), (28, 41, 58))
}
pub(super) fn soft_blue() -> Color32 {
    tone((234, 241, 254), (36, 51, 77))
}
pub(super) fn soft_line() -> Color32 {
    tone((206, 220, 247), (63, 83, 116))
}
