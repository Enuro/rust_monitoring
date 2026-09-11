use crate::app::{
    App, CurrentScreen, format_bytes, format_bytes_per_sec, format_duration, push_history,
    to_sparkline_data,
};
use crate::render3d::{project, Vec3};
use crate::theme;
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::prelude::Modifier;
use ratatui::style::{Color, Style};
use ratatui::text::{Line as TextLine, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Gauge, List, ListItem, Paragraph, Row, Sparkline,
    Table, Wrap,
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};

pub fn ui(frame: &mut Frame, app: &mut App) {
    if app.booting {
        ui_boot(frame, app);
        return;
    }
    collect_metrics(app);
    match app.current_screen {
        CurrentScreen::CPUScreen => ui_cpu(frame, app),
        CurrentScreen::MemoryScreen => ui_memory(frame, app),
        CurrentScreen::GPUScreen => ui_gpu(frame, app),
        CurrentScreen::NetworkScreen => ui_network(frame, app),
        CurrentScreen::DiskScreen => ui_disk(frame, app),
        CurrentScreen::TaskListScreen => ui_process(frame, app),
        CurrentScreen::Main => ui_main(frame, app),
    }
    if app.picker_open {
        ui_picker(frame, app);
    }
}

fn collect_metrics(app: &mut App) {
    // CPU (persistent System lives in App so the delta between refreshes is correct)
    app.system_cpu.refresh_cpu_usage();
    let global = app.system_cpu.global_cpu_usage();
    push_history(&mut app.cpu_history, global as f64);
    for (i, cpu) in app.system_cpu.cpus().iter().enumerate() {
        if i < app.cpu_per_core_history.len() {
            push_history(&mut app.cpu_per_core_history[i], cpu.cpu_usage() as f64);
        }
    }

    app.system_memory.refresh_memory();
    let used_memory = app.system_memory.used_memory() as f64;
    let total_memory = app.system_memory.total_memory() as f64;
    if total_memory > 0.0 {
        push_history(&mut app.ram_history, used_memory / total_memory * 100.0);
    }

    app.disks.refresh(false);
    let mut total_usage: f64 = 0.0;
    for disk in app.disks.list() {
        let total = disk.total_space() as f64;
        let avail = disk.available_space() as f64;
        if total > 0.0 {
            total_usage += (1.0 - avail / total) * 100.0;
        }
    }
    let dc = app.disks.list().len();
    let avg = if dc > 0 { total_usage / dc as f64 } else { 0.0 };
    push_history(&mut app.disk_history, avg);

    if let Some(nvml) = &app.nvml
        && let Ok(dev) = nvml.device_by_index(0)
        && let Ok(mem) = dev.memory_info()
    {
        push_history(
            &mut app.gpu_memory_history,
            mem.used as f64 / mem.total as f64 * 100.0,
        );
    }

    app.networks.refresh(false);
    let mut rx_delta: u64 = 0;
    let mut tx_delta: u64 = 0;
    for (_iface, data) in &app.networks {
        rx_delta = rx_delta.saturating_add(data.received());
        tx_delta = tx_delta.saturating_add(data.transmitted());
    }
    let tick_secs = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.as_secs_f64();
    push_history(&mut app.net_download_history, rx_delta as f64 / tick_secs);
    push_history(&mut app.net_upload_history, tx_delta as f64 / tick_secs);

    app.processes.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::everything(),
    );

    app.frame_count = app.frame_count.wrapping_add(1);
}

fn load_color(percent: f64) -> Color {
    theme::severity_color(percent)
}

/// Псевдо-загрузка корабельных систем с эффектом печати.
fn ui_boot(frame: &mut Frame, app: &mut App) {
    const SCRIPT: [&str; 11] = [
        "> UESC MARATHON — ONBOARD SYSTEMS  v0.1",
        "> Initializing core systems ...",
        "> Leela ..................... ONLINE",
        "> Reactor core .............. ONLINE",
        "> Core memory banks ......... ONLINE",
        "> Sensor array .............. ONLINE",
        "> Subspace comms ............ ONLINE",
        "> Data vaults ............... MOUNTED",
        "> Durandal: \"I awoke, and the world had changed.\"",
        "",
        "> Все системы в норме. Нажмите любую клавишу для входа.",
    ];
    const CPS: f64 = 48.0; // символов в секунду

    let elapsed = app.boot_start.elapsed().as_secs_f64();
    let total_chars: f64 = SCRIPT.iter().map(|l| l.chars().count() as f64 + 1.0).sum();
    if elapsed > total_chars / CPS + 1.4 {
        app.booting = false;
    }

    let cursor_on = (elapsed * 2.0) as u64 % 2 == 0;
    let mut budget = (elapsed * CPS) as i64;
    let mut lines: Vec<TextLine> = Vec::new();
    for raw in SCRIPT.iter() {
        if budget <= 0 {
            break;
        }
        let len = raw.chars().count() as i64;
        if budget > len {
            lines.push(TextLine::from(Span::styled(
                (*raw).to_string(),
                Style::default().fg(theme::AMBER),
            )));
            budget -= len + 1;
        } else {
            let shown: String = raw.chars().take(budget as usize).collect();
            let shown = if cursor_on { format!("{shown}█") } else { shown };
            lines.push(TextLine::from(Span::styled(
                shown,
                Style::default().fg(theme::AMBER_BRIGHT),
            )));
            budget = 0;
        }
    }

    let area = centered_rect(74, (SCRIPT.len() + 2) as u16, frame.area());
    frame.render_widget(Clear, area);
    let panel = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title(" UESC MARATHON · BOOT SEQUENCE ")
                .style(Style::default().fg(theme::AMBER).bg(theme::VOID)),
        )
        .alignment(Alignment::Left);
    frame.render_widget(panel, area);
}

/// Готовый «реакторный» гейдж: двойная рамка, цвет по нагрузке, метка с уровнем.
fn system_gauge(title: &str, percent: f64) -> Gauge<'_> {
    let c = theme::severity_color(percent);
    Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title(title)
                .style(Style::default().fg(c)),
        )
        .gauge_style(
            Style::default()
                .fg(c)
                .bg(theme::VOID)
                .add_modifier(Modifier::BOLD),
        )
        .ratio((percent / 100.0).clamp(0.0, 1.0))
        .label(format!("{percent:.1}%  {}", theme::severity_label(percent)))
}

/// ASCII-рендер каркаса модели: проецируем рёбра в сетку символов и
/// растеризуем линии (Брезенхэм) с буфером глубины и рампой яркости.
fn hull_ascii(app: &App, w: u16, h: u16) -> Text<'static> {
    let w = w as usize;
    let h = h as usize;
    if w == 0 || h == 0 {
        return Text::default();
    }
    // Рампа яркости: дальше → ближе.
    const RAMP: &[u8] = b".:-=+*oOX#@";

    let ay = (app.frame_count as f64) * 0.04;
    let ax = (app.frame_count as f64) * 0.018;
    let rotated: Vec<Vec3> = app
        .mesh
        .vertices
        .iter()
        .map(|v| v.rotate_y(ay).rotate_x(ax))
        .collect();
    let proj: Vec<(f64, f64)> = rotated.iter().map(|v| project(*v, 4.0)).collect();

    // Автоподгон масштаба под текущий разворот + диапазон глубины для теней.
    let mut maxr = 1e-6_f64;
    let mut zmin = f64::INFINITY;
    let mut zmax = f64::NEG_INFINITY;
    for (i, &(px, py)) in proj.iter().enumerate() {
        maxr = maxr.max(px.abs()).max(py.abs());
        zmin = zmin.min(rotated[i].z);
        zmax = zmax.max(rotated[i].z);
    }
    let zspan = (zmax - zmin).max(1e-6);
    let cx = w as f64 / 2.0;
    let cy = h as f64 / 2.0;
    // Ячейки терминала вдвое выше своей ширины → по X умножаем на 2.
    let fit = (cx / 2.0).min(cy) * 0.92 / maxr;

    let mut chars = vec![b' '; w * h];
    let mut depth = vec![f64::INFINITY; w * h];

    for (a, b) in &app.mesh.edges {
        let (pax, pay) = proj[*a];
        let (pbx, pby) = proj[*b];
        let x0 = (cx + pax * fit * 2.0).round() as i32;
        let y0 = (cy - pay * fit).round() as i32;
        let x1 = (cx + pbx * fit * 2.0).round() as i32;
        let y1 = (cy - pby * fit).round() as i32;
        let za = rotated[*a].z;
        let zb = rotated[*b].z;

        // Брезенхэм с интерполяцией глубины вдоль ребра.
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let (mut x, mut y) = (x0, y0);
        let steps = dx.max(-dy).max(1);
        let mut i = 0;
        loop {
            let t = i as f64 / steps as f64;
            let z = za + (zb - za) * t;
            if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                let idx = y as usize * w + x as usize;
                if z < depth[idx] {
                    depth[idx] = z;
                    let norm = ((zmax - z) / zspan).clamp(0.0, 1.0); // ближе → 1
                    let ri =
                        ((norm * (RAMP.len() - 1) as f64).round() as usize).min(RAMP.len() - 1);
                    chars[idx] = RAMP[ri];
                }
            }
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
            i += 1;
        }
    }

    let lines: Vec<TextLine<'static>> = (0..h)
        .map(|row| {
            let s: String = chars[row * w..(row + 1) * w]
                .iter()
                .map(|&c| c as char)
                .collect();
            TextLine::from(Span::styled(s, Style::default().fg(theme::AMBER)))
        })
        .collect();
    Text::from(lines)
}

fn ui_main(frame: &mut Frame, app: &App) {
    let show_charts = frame.area().width >= 100;
    let row_constraints: [Constraint; 2] = if show_charts {
        [Constraint::Percentage(40), Constraint::Percentage(60)]
    } else {
        [Constraint::Percentage(100), Constraint::Percentage(0)]
    };

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(frame.area());

    // Текущие показания.
    let cpu_inf = app.cpu_history.back().copied().unwrap_or(0.0);
    let memory_inf = app.ram_history.back().copied().unwrap_or(0.0);
    let used_disk = app.disk_history.back().copied().unwrap_or(0.0);
    let gpu_pct = app.gpu_memory_history.back().copied();
    let rx_bps = app.net_download_history.back().copied().unwrap_or(0.0);
    let tx_bps = app.net_upload_history.back().copied().unwrap_or(0.0);
    let worst = cpu_inf
        .max(memory_inf)
        .max(used_disk)
        .max(gpu_pct.unwrap_or(0.0));

    // ===== Шапка =====
    // Заголовок и ALERT — в РАЗНЫХ фиксированных областях строки, поэтому
    // мигание ALERT не сдвигает заголовок (он всегда центрирован в середине).
    let header_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(10),
            Constraint::Min(0),
            Constraint::Length(10),
        ])
        .split(outer[0]);
    let title = Paragraph::new(Span::styled(
        "UESC MARATHON · ONBOARD SYSTEMS",
        Style::default()
            .fg(theme::AMBER_BRIGHT)
            .add_modifier(Modifier::BOLD),
    ))
    .alignment(Alignment::Center);
    frame.render_widget(title, header_chunks[1]);
    if worst >= 80.0 && (app.frame_count / 3) % 2 == 0 {
        let alert = Paragraph::new(Span::styled(
            "● ALERT ",
            Style::default().fg(theme::ALERT).add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Right);
        frame.render_widget(alert, header_chunks[2]);
    }

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(outer[1]);

    let chunks_data = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Ratio(1, 6); 6])
        .split(chunks[1]);

    let cpu_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(row_constraints)
        .split(chunks_data[0]);
    let gpu_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(row_constraints)
        .split(chunks_data[1]);
    let memory_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(row_constraints)
        .split(chunks_data[2]);
    let net_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(row_constraints)
        .split(chunks_data[3]);
    let disk_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(row_constraints)
        .split(chunks_data[4]);

    // ===== Гейджи систем =====
    frame.render_widget(system_gauge(" REACTOR ◊ CORE LOAD ", cpu_inf), cpu_chunks[0]);
    frame.render_widget(system_gauge(" CORE MEMORY ", memory_inf), memory_chunks[0]);
    frame.render_widget(system_gauge(" DATA VAULTS ", used_disk), disk_chunks[0]);
    match gpu_pct {
        Some(p) => frame.render_widget(system_gauge(" SENSOR ARRAY ", p), gpu_chunks[0]),
        None => {
            let offline = Gauge::default()
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Double)
                        .title(" SENSOR ARRAY ")
                        .style(Style::default().fg(theme::AMBER_DIM)),
                )
                .gauge_style(Style::default().fg(theme::AMBER_DIM).bg(theme::VOID))
                .ratio(0.0)
                .label("OFFLINE");
            frame.render_widget(offline, gpu_chunks[0]);
        }
    }

    // ===== Подпространственная связь =====
    let comms = Paragraph::new(Text::styled(
        format!(
            "↓ {}\n↑ {}",
            format_bytes_per_sec(rx_bps),
            format_bytes_per_sec(tx_bps),
        ),
        Style::default().fg(theme::AMBER).add_modifier(Modifier::BOLD),
    ))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title(" SUBSPACE COMMS ")
            .style(Style::default().fg(theme::AMBER)),
    )
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(comms, net_chunks[0]);

    // ===== Голограмма корпуса (ASCII 3D) =====
    let hull_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .title(" HULL SCHEMATIC ")
        .style(Style::default().fg(theme::AMBER));
    let hull_inner = hull_block.inner(chunks[0]);
    frame.render_widget(hull_block, chunks[0]);
    let hull = Paragraph::new(hull_ascii(app, hull_inner.width, hull_inner.height));
    frame.render_widget(hull, hull_inner);

    // ===== Спарклайны (на широком экране) =====
    if show_charts {
        let cpu_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(theme::AMBER_DIM)),
            )
            .data(to_sparkline_data(&app.cpu_history, 100.0))
            .max(10000)
            .style(Style::default().fg(theme::severity_color(cpu_inf)));
        frame.render_widget(cpu_sparkline, cpu_chunks[1]);

        let gpu_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(theme::AMBER_DIM)),
            )
            .data(to_sparkline_data(&app.gpu_memory_history, 100.0))
            .max(10000)
            .style(Style::default().fg(theme::severity_color(gpu_pct.unwrap_or(0.0))));
        frame.render_widget(gpu_sparkline, gpu_chunks[1]);

        let memory_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(theme::AMBER_DIM)),
            )
            .data(to_sparkline_data(&app.ram_history, 100.0))
            .max(10000)
            .style(Style::default().fg(theme::severity_color(memory_inf)));
        frame.render_widget(memory_sparkline, memory_chunks[1]);

        let disk_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .style(Style::default().fg(theme::AMBER_DIM)),
            )
            .data(to_sparkline_data(&app.disk_history, 100.0))
            .max(10000)
            .style(Style::default().fg(theme::severity_color(used_disk)));
        frame.render_widget(disk_sparkline, disk_chunks[1]);

        // Два ОТДЕЛЬНЫХ блока: делим область сети пополам по вертикали,
        // и каждый спарклайн получает собственную рамку с заголовком.
        let net_inner = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(net_chunks[1]);

        let net_dl_max = app
            .net_download_history
            .iter()
            .copied()
            .fold(1.0_f64, f64::max);
        let net_ul_max = app
            .net_upload_history
            .iter()
            .copied()
            .fold(1.0_f64, f64::max);

        let dl_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Double)
                    .title(" RX · Receive ")
                    .style(Style::default().fg(theme::AMBER)),
            )
            .data(to_sparkline_data(&app.net_download_history, 1.0))
            .max(net_dl_max as u64)
            .style(Style::default().fg(theme::AMBER));
        frame.render_widget(dl_sparkline, net_inner[0]);

        let ul_sparkline = Sparkline::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Double)
                    .title(" TX · Transmit ")
                    .style(Style::default().fg(theme::AMBER_BRIGHT)),
            )
            .data(to_sparkline_data(&app.net_upload_history, 1.0))
            .max(net_ul_max as u64)
            .style(Style::default().fg(theme::AMBER_BRIGHT));
        frame.render_widget(ul_sparkline, net_inner[1]);
    }

    // ===== Доминирующая подсистема (топ-процесс) =====
    let top_proc = app.processes.processes().values().max_by(|a, b| {
        a.cpu_usage()
            .partial_cmp(&b.cpu_usage())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let process_text = match top_proc {
        Some(p) => format!(
            "{}\nCPU {:.1}%   MEM {} MB",
            p.name().to_string_lossy(),
            p.cpu_usage(),
            p.memory() / 1024 / 1024,
        ),
        None => "N/A".to_string(),
    };
    let process_paragraph = Paragraph::new(Text::styled(
        process_text,
        Style::default().fg(theme::AMBER).add_modifier(Modifier::BOLD),
    ))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title(" ACTIVE SUBSYSTEMS · dominant ")
            .style(Style::default().fg(theme::AMBER)),
    )
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(process_paragraph, chunks_data[5]);

    // ===== Голос корабельного ИИ =====
    let (voice, msg) = theme::ai_voice(worst);
    let ai = Paragraph::new(TextLine::from(vec![
        Span::styled(
            format!(" {voice}: "),
            Style::default()
                .fg(theme::severity_color(worst))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(msg, Style::default().fg(theme::AMBER)),
    ]))
    .style(Style::default().bg(theme::VOID))
    .alignment(Alignment::Left);
    frame.render_widget(ai, outer[2]);

    // ===== Подсказки (рус.) =====
    let hint = Paragraph::new(
        " [C] Реактор  [M] Память  [G] Сенсоры  [N] Связь  [D] Хранилища  [T] Процессы  [O] Схема  [Q] Выход ",
    )
    .style(Style::default().fg(theme::AMBER_DIM))
    .alignment(Alignment::Center);
    frame.render_widget(hint, outer[3]);
}

fn ui_cpu(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(7),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);

    frame.render_widget(detail_header("REACTOR ◊ CORE", theme::AMBER), chunks[0]);

    // Overall block: text + history sparkline
    let cpu_now = app.cpu_history.back().copied().unwrap_or(0.0);
    let cpu_color = load_color(cpu_now);
    let overall_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);

    let cores = app.system_cpu.cpus().len();
    let brand = app
        .system_cpu
        .cpus()
        .first()
        .map(|c| c.brand().to_string())
        .unwrap_or_default();
    let overall_text = Paragraph::new(Text::styled(
        format!("{:.1}%\n{} cores\n{}", cpu_now, cores, brand),
        Style::default().fg(cpu_color).add_modifier(Modifier::BOLD),
    ))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title("Core Output")
            .style(Style::default().fg(cpu_color)),
    )
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(overall_text, overall_layout[0]);

    let overall_sparkline = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("History")
                .style(Style::default().fg(cpu_color)),
        )
        .data(to_sparkline_data(&app.cpu_history, 100.0))
        .max(10000)
        .style(Style::default().fg(cpu_color));
    frame.render_widget(overall_sparkline, overall_layout[1]);

    // Per-core grid
    let core_count = app.cpu_per_core_history.len();
    if core_count > 0 {
        let cols = ((core_count as f64).sqrt().ceil() as usize).max(1);
        let rows = core_count.div_ceil(cols);

        let row_constraints: Vec<Constraint> =
            (0..rows).map(|_| Constraint::Ratio(1, rows as u32)).collect();
        let row_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(row_constraints)
            .split(chunks[2]);

        let col_constraints: Vec<Constraint> =
            (0..cols).map(|_| Constraint::Ratio(1, cols as u32)).collect();

        for r in 0..rows {
            let cell_chunks = Layout::default()
                .direction(Direction::Horizontal)
                .constraints(col_constraints.clone())
                .split(row_chunks[r]);

            for c in 0..cols {
                let idx = r * cols + c;
                if idx >= core_count {
                    break;
                }
                let history = &app.cpu_per_core_history[idx];
                let current = history.back().copied().unwrap_or(0.0);
                let color = load_color(current);
                let sparkline = Sparkline::default()
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(format!(" Node {} · {:>5.1}% ", idx, current))
                            .style(Style::default().fg(color)),
                    )
                    .data(to_sparkline_data(history, 100.0))
                    .max(10000)
                    .style(Style::default().fg(color));
                frame.render_widget(sparkline, cell_chunks[c]);
            }
        }
    }

    // Footer
    let footer = Paragraph::new(format!(" Обнаружено вычислительных ядер: {} ", core_count))
        .style(Style::default().fg(theme::AMBER_DIM))
        .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[3]);
}

fn detail_header(title: &str, accent: Color) -> Paragraph<'_> {
    Paragraph::new(format!(" {title} — [Esc] назад   [Q] выход "))
        .style(
            Style::default()
                .fg(Color::Black)
                .bg(accent)
                .add_modifier(Modifier::BOLD),
        )
        .alignment(Alignment::Center)
}

fn kv_line<'a>(label: &'a str, value: String, color: Color) -> TextLine<'a> {
    TextLine::from(vec![
        Span::styled(
            format!("{label:<14}"),
            Style::default().fg(theme::AMBER_DIM),
        ),
        Span::styled(
            value,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
}

fn ui_memory(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(8),
        ])
        .split(area);

    frame.render_widget(detail_header("CORE MEMORY", theme::AMBER), chunks[0]);

    let total = app.system_memory.total_memory();
    let used = app.system_memory.used_memory();
    let avail = app.system_memory.available_memory();
    let free = app.system_memory.free_memory();
    let swap_total = app.system_memory.total_swap();
    let swap_used = app.system_memory.used_swap();
    let swap_free = app.system_memory.free_swap();

    let percent = if total > 0 {
        used as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    let swap_percent = if swap_total > 0 {
        swap_used as f64 / swap_total as f64 * 100.0
    } else {
        0.0
    };
    let color = load_color(percent);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(chunks[1]);

    let lines = vec![
        TextLine::from(Span::styled(
            format!("{percent:.1}%"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )),
        TextLine::from(""),
        kv_line("Total", format_bytes(total), theme::AMBER_BRIGHT),
        kv_line("Used", format_bytes(used), color),
        kv_line("Available", format_bytes(avail), theme::AMBER),
        kv_line("Free", format_bytes(free), theme::AMBER_BRIGHT),
        TextLine::from(""),
        TextLine::from(Span::styled(
            format!("Swap  {swap_percent:.1}%"),
            Style::default()
                .fg(load_color(swap_percent))
                .add_modifier(Modifier::BOLD),
        )),
        kv_line("Swap total", format_bytes(swap_total), theme::AMBER_BRIGHT),
        kv_line("Swap used", format_bytes(swap_used), load_color(swap_percent)),
        kv_line("Swap free", format_bytes(swap_free), theme::AMBER_BRIGHT),
    ];
    let text_panel = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("Memory Banks")
                .style(Style::default().fg(theme::AMBER)),
        )
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    frame.render_widget(text_panel, body[0]);

    let sparkline = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("Memory Banks · history")
                .style(Style::default().fg(color)),
        )
        .data(to_sparkline_data(&app.ram_history, 100.0))
        .max(10000)
        .style(Style::default().fg(color));
    frame.render_widget(sparkline, body[1]);

    let top_mem: Vec<_> = {
        let mut v: Vec<_> = app.processes.processes().values().collect();
        v.sort_by(|a, b| b.memory().cmp(&a.memory()));
        v.into_iter().take(6).collect()
    };
    let rows: Vec<Row> = top_mem
        .iter()
        .map(|p| {
            Row::new(vec![
                Cell::from(format!("{}", p.pid())),
                Cell::from(p.name().to_string_lossy().to_string()),
                Cell::from(format_bytes(p.memory())),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(8),
            Constraint::Min(10),
            Constraint::Length(12),
        ],
    )
    .header(
        Row::new(vec!["PID", "Subsystem", "Memory"]).style(
            Style::default()
                .fg(theme::AMBER_BRIGHT)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title("Top Memory Subsystems")
            .style(Style::default().fg(theme::AMBER)),
    );
    frame.render_widget(table, chunks[2]);
}

fn ui_gpu(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(area);

    frame.render_widget(detail_header("SENSOR ARRAY", theme::AMBER), chunks[0]);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(chunks[1]);

    let lines: Vec<TextLine> = match app.nvml.as_ref().and_then(|n| n.device_by_index(0).ok()) {
        Some(dev) => {
            let name = dev.name().unwrap_or_else(|_| "Unknown sensor".to_string());
            let mem = dev.memory_info().ok();
            let util = dev.utilization_rates().ok();
            let temp = dev.temperature(TemperatureSensor::Gpu).ok();
            let power_mw = dev.power_usage().ok();
            let fan = dev.fan_speed(0).ok();

            let mut out = vec![
                TextLine::from(Span::styled(
                    name,
                    Style::default()
                        .fg(theme::AMBER_BRIGHT)
                        .add_modifier(Modifier::BOLD),
                )),
                TextLine::from(""),
            ];
            if let Some(m) = mem {
                let p = m.used as f64 / m.total as f64 * 100.0;
                out.push(TextLine::from(Span::styled(
                    format!("Memory   {p:.1}%"),
                    Style::default()
                        .fg(load_color(p))
                        .add_modifier(Modifier::BOLD),
                )));
                out.push(kv_line("Mem used", format_bytes(m.used), load_color(p)));
                out.push(kv_line("Mem total", format_bytes(m.total), theme::AMBER_BRIGHT));
                out.push(kv_line("Mem free", format_bytes(m.free), theme::AMBER));
                out.push(TextLine::from(""));
            }
            if let Some(u) = util {
                out.push(kv_line(
                    "Sensor util",
                    format!("{} %", u.gpu),
                    load_color(u.gpu as f64),
                ));
                out.push(kv_line(
                    "Mem util",
                    format!("{} %", u.memory),
                    load_color(u.memory as f64),
                ));
            }
            if let Some(t) = temp {
                let c = if t >= 80 {
                    theme::ALERT
                } else if t >= 65 {
                    theme::CAUTION
                } else {
                    theme::AMBER
                };
                out.push(kv_line("Temperature", format!("{t} °C"), c));
            }
            if let Some(mw) = power_mw {
                out.push(kv_line(
                    "Power",
                    format!("{:.1} W", mw as f64 / 1000.0),
                    theme::AMBER,
                ));
            }
            if let Some(f) = fan {
                out.push(kv_line("Fan", format!("{f} %"), theme::AMBER_BRIGHT));
            }
            out
        }
        None => vec![TextLine::from(Span::styled(
            "Sensor array offline (NVML unavailable).",
            Style::default().fg(theme::AMBER_DIM),
        ))],
    };

    let info = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("Sensor Array")
                .style(Style::default().fg(theme::AMBER)),
        )
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: false });
    frame.render_widget(info, body[0]);

    let gpu_now = app.gpu_memory_history.back().copied().unwrap_or(0.0);
    let color = load_color(gpu_now);
    let sparkline = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("Sensor Array · history")
                .style(Style::default().fg(color)),
        )
        .data(to_sparkline_data(&app.gpu_memory_history, 100.0))
        .max(10000)
        .style(Style::default().fg(color));
    frame.render_widget(sparkline, body[1]);
}

fn ui_network(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(7),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(detail_header("SUBSPACE COMMS", theme::AMBER), chunks[0]);

    let dl = app.net_download_history.back().copied().unwrap_or(0.0);
    let ul = app.net_upload_history.back().copied().unwrap_or(0.0);
    let dl_max = app.net_download_history.iter().copied().fold(1.0_f64, f64::max);
    let ul_max = app.net_upload_history.iter().copied().fold(1.0_f64, f64::max);

    let top = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[1]);
    let dl_panel = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title(format!(" ↓ Receive · {} ", format_bytes_per_sec(dl)))
                .style(Style::default().fg(theme::AMBER)),
        )
        .data(to_sparkline_data(&app.net_download_history, 1.0))
        .max(dl_max as u64)
        .style(Style::default().fg(theme::AMBER));
    frame.render_widget(dl_panel, top[0]);
    let ul_panel = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title(format!(" ↑ Transmit · {} ", format_bytes_per_sec(ul)))
                .style(Style::default().fg(theme::AMBER_BRIGHT)),
        )
        .data(to_sparkline_data(&app.net_upload_history, 1.0))
        .max(ul_max as u64)
        .style(Style::default().fg(theme::AMBER_BRIGHT));
    frame.render_widget(ul_panel, top[1]);

    let tick_secs = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.as_secs_f64();
    let mut ifaces: Vec<_> = app.networks.iter().collect();
    ifaces.sort_by(|a, b| b.1.total_received().cmp(&a.1.total_received()));
    let rows: Vec<Row> = ifaces
        .iter()
        .map(|(name, data)| {
            let rx_sec = data.received() as f64 / tick_secs;
            let tx_sec = data.transmitted() as f64 / tick_secs;
            Row::new(vec![
                Cell::from(name.to_string()),
                Cell::from(format_bytes_per_sec(rx_sec)).style(Style::default().fg(theme::AMBER)),
                Cell::from(format_bytes_per_sec(tx_sec))
                    .style(Style::default().fg(theme::AMBER_BRIGHT)),
                Cell::from(format_bytes(data.total_received())),
                Cell::from(format_bytes(data.total_transmitted())),
                Cell::from(data.mac_address().to_string()),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Min(8),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(20),
        ],
    )
    .header(
        Row::new(vec!["Channel", "↓ /s", "↑ /s", "Total ↓", "Total ↑", "MAC"]).style(
            Style::default()
                .fg(theme::AMBER_BRIGHT)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title("Comms Channels")
            .style(Style::default().fg(theme::AMBER)),
    );
    frame.render_widget(table, chunks[2]);
}

fn ui_disk(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(5),
            Constraint::Min(0),
        ])
        .split(area);

    frame.render_widget(detail_header("DATA VAULTS", theme::AMBER), chunks[0]);

    let avg = app.disk_history.back().copied().unwrap_or(0.0);
    let color = load_color(avg);
    let summary_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);
    let summary = Paragraph::new(Text::styled(
        format!("Avg {avg:.1}%\n{} vaults", app.disks.list().len()),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    ))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title("Vault Capacity")
            .style(Style::default().fg(color)),
    )
    .alignment(Alignment::Center);
    frame.render_widget(summary, summary_layout[0]);
    let sparkline = Sparkline::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title("Capacity · history")
                .style(Style::default().fg(color)),
        )
        .data(to_sparkline_data(&app.disk_history, 100.0))
        .max(10000)
        .style(Style::default().fg(color));
    frame.render_widget(sparkline, summary_layout[1]);

    let rows: Vec<Row> = app
        .disks
        .list()
        .iter()
        .map(|d| {
            let total = d.total_space();
            let avail = d.available_space();
            let used = total.saturating_sub(avail);
            let p = if total > 0 {
                used as f64 / total as f64 * 100.0
            } else {
                0.0
            };
            let pc = load_color(p);
            Row::new(vec![
                Cell::from(d.name().to_string_lossy().to_string()),
                Cell::from(d.mount_point().to_string_lossy().to_string()),
                Cell::from(d.file_system().to_string_lossy().to_string()),
                Cell::from(format!("{:?}", d.kind())),
                Cell::from(format_bytes(total)),
                Cell::from(format_bytes(used)).style(Style::default().fg(pc)),
                Cell::from(format_bytes(avail)).style(Style::default().fg(theme::AMBER)),
                Cell::from(format!("{p:.1} %")).style(Style::default().fg(pc)),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(14),
            Constraint::Length(16),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(8),
        ],
    )
    .header(
        Row::new(vec![
            "Name", "Mount", "FS", "Kind", "Total", "Used", "Avail", "Use",
        ])
        .style(
            Style::default()
                .fg(theme::AMBER_BRIGHT)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title("Data Vaults")
            .style(Style::default().fg(theme::AMBER)),
    );
    frame.render_widget(table, chunks[2]);
}

fn ui_process(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(area);

    frame.render_widget(detail_header("ACTIVE SUBSYSTEMS", theme::AMBER), chunks[0]);

    let core_count = app.system_cpu.cpus().len().max(1) as f32;
    let visible = (chunks[1].height.saturating_sub(2)) as usize;

    let mut procs: Vec<_> = app.processes.processes().values().collect();
    procs.sort_by(|a, b| {
        b.cpu_usage()
            .partial_cmp(&a.cpu_usage())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let rows: Vec<Row> = procs
        .iter()
        .take(visible)
        .map(|p| {
            let cpu = p.cpu_usage();
            let cpu_norm = cpu / core_count;
            let cpu_color = load_color(cpu_norm as f64);
            Row::new(vec![
                Cell::from(format!("{}", p.pid())),
                Cell::from(p.name().to_string_lossy().to_string()),
                Cell::from(format!("{cpu:>5.1} %")).style(Style::default().fg(cpu_color)),
                Cell::from(format_bytes(p.memory())),
                Cell::from(format_duration(p.run_time())),
            ])
        })
        .collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(8),
            Constraint::Min(20),
            Constraint::Length(10),
            Constraint::Length(12),
            Constraint::Length(14),
        ],
    )
    .header(
        Row::new(vec!["PID", "Subsystem", "Load", "Memory", "Uptime"]).style(
            Style::default()
                .fg(theme::AMBER_BRIGHT)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .title(format!(" Active subsystems · top {} by load ", visible))
            .style(Style::default().fg(theme::AMBER)),
    );
    frame.render_widget(table, chunks[1]);

    let footer = Paragraph::new(format!(
        " Всего подсистем: {} · нагрузка нормирована на {} ядер ",
        app.processes.processes().len(),
        core_count as u32
    ))
    .style(Style::default().fg(theme::AMBER_DIM))
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[2]);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn ui_picker(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let popup = centered_rect(46, 14, area);
    frame.render_widget(Clear, popup);

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(popup);

    let items: Vec<ListItem> = app
        .picker_models
        .iter()
        .map(|m| ListItem::new(m.display_name()))
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .title(" Select schematic ")
                .style(Style::default().fg(theme::AMBER)),
        )
        .highlight_style(
            Style::default()
                .bg(theme::AMBER)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, layout[0], &mut app.picker_state);

    let footer = Paragraph::new(" ↑/↓ выбор · Enter загрузить · Esc отмена ")
        .style(Style::default().fg(theme::AMBER_DIM))
        .alignment(Alignment::Center);
    frame.render_widget(footer, layout[1]);
}
