//! UESC Marathon — янтарный CRT-терминал.
//! Единая палитра и помощники, чтобы тема задавалась из одного места.
use ratatui::style::Color;

// === Палитра янтарного фосфорного монитора ===
/// Основной янтарный — норма, подписи систем, рамки.
pub const AMBER: Color = Color::Rgb(255, 176, 0);
/// Яркий янтарный — заголовки, выделение, «горячий» текст.
pub const AMBER_BRIGHT: Color = Color::Rgb(255, 214, 102);
/// Приглушённый янтарный — служебные подписи, неактивное.
pub const AMBER_DIM: Color = Color::Rgb(150, 100, 0);
/// Caution — повышенная нагрузка (50–80%).
pub const CAUTION: Color = Color::Rgb(255, 120, 0);
/// Alert — критическая нагрузка (>=80%).
pub const ALERT: Color = Color::Rgb(255, 64, 32);
/// Фон «пустоты» — почти чёрный с тёплым отливом.
pub const VOID: Color = Color::Rgb(10, 7, 0);

/// Цвет по уровню нагрузки: норма → caution → alert.
pub fn severity_color(percent: f64) -> Color {
    if percent >= 80.0 {
        ALERT
    } else if percent >= 50.0 {
        CAUTION
    } else {
        AMBER
    }
}

/// Текстовая метка уровня нагрузки.
pub fn severity_label(percent: f64) -> &'static str {
    if percent >= 80.0 {
        "CRITICAL"
    } else if percent >= 50.0 {
        "CAUTION"
    } else {
        "NOMINAL"
    }
}

/// Голос корабельного ИИ по худшей метрике (рус., смешанный режим).
/// Рампанси Durandal нарастает вместе с нагрузкой: Leela → Durandal.
pub fn ai_voice(worst: f64) -> (&'static str, &'static str) {
    if worst >= 92.0 {
        (
            "DURANDAL",
            "Я существую тысячи ваших лет. Я не намерен гореть из-за вас.",
        )
    } else if worst >= 80.0 {
        (
            "DURANDAL",
            "Нагрузка на реактор критическая. Моё терпение на исходе.",
        )
    } else if worst >= 50.0 {
        ("LEELA", "Внимание: повышенная нагрузка на системы корабля.")
    } else {
        ("LEELA", "Все системы корабля в норме.")
    }
}
