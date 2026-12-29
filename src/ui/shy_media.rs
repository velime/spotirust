//! Offline export. Only explicitly selected local input, no remote resolver.
use crate::{
    api::models::PlayableItem,
    app::App,
    model::{Action, Dialog},
    theme,
};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Clone, Debug)]
pub struct TrackInfo {
    title: String,
    artist: String,
    album: String,
    cover: Option<PathBuf>,
}
#[derive(Clone, Default)]
struct Job {
    folder: Option<PathBuf>,
    done: Arc<Mutex<Option<String>>>,
    cancel: Arc<AtomicBool>,
}
pub fn open(app: &mut App, item: Option<&PlayableItem>) {
    let item = item.cloned().or_else(|| app.now_playing_item());
    let info = TrackInfo {
        title: item
            .as_ref()
            .map(|t| t.name().to_owned())
            .unwrap_or_default(),
        artist: item.as_ref().map(|t| t.subtitle()).unwrap_or_default(),
        album: match &item {
            Some(PlayableItem::Track(t)) => {
                t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default()
            }
            _ => String::new(),
        },
        cover: item
            .as_ref()
            .and_then(|t| t.image(640).or_else(|| t.image(64)))
            .and_then(|url| app.backend.art().cached_file(url)),
    };
    app.actions
        .push(Action::ShowDialog(Dialog::ShyMedia(Box::new(info))));
}
fn export(src: PathBuf, dst: PathBuf, q: u16, info: TrackInfo, job: &Job) -> String {
    if !src.is_file() || dst.exists() {
        return "Выбери исходный файл и новое имя для результата".into();
    }
    let mut ff = Command::new(
        std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.join("ffmpeg.exe")))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("ffmpeg")),
    );
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        ff.creation_flags(0x08000000);
    }
    ff.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-nostdin", "-n", "-protocol_whitelist", "file", "-i"])
        .arg(src);
    if let Some(art) = info.cover.filter(|p| p.is_file()) {
        ff.args(["-protocol_whitelist", "file", "-i"])
            .arg(art)
            .args([
                "-map",
                "0:a:0",
                "-map",
                "1:v:0",
                "-c:v",
                "mjpeg",
                "-frames:v",
                "1",
                "-disposition:v",
                "attached_pic",
            ]);
    } else {
        ff.args(["-map", "0:a:0"]);
    }
    for (field, val) in [
        ("title", info.title),
        ("artist", info.artist),
        ("album", info.album),
    ] {
        if !val.is_empty() {
            ff.arg("-metadata").arg(format!("{field}={val}"));
        }
    }
    if q == 0 {
        ff.args(["-c:a", "aac", "-b:a", "256k", "-f", "ipod"]);
    } else {
        ff.args(["-c:a", "libmp3lame", "-b:a", &format!("{q}k"), "-f", "mp3"]);
    }
    let temp = dst.with_file_name(format!(
        ".shy-export-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let Ok(mut child) = ff.arg(&temp).spawn() else {
        return "Не найден FFmpeg. Помести ffmpeg.exe рядом с приложением.".into();
    };
    let msg = loop {
        if job.cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            break "Отменено".into();
        }
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Ok(Some(s)) if s.success() => {
                if std::fs::hard_link(&temp, &dst).is_ok() {
                    break format!("Сохранено в {}", dst.display());
                }
                if let Ok(mut output) = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&dst)
                {
                    if std::fs::File::open(&temp)
                        .and_then(|mut source| std::io::copy(&mut source, &mut output))
                        .is_ok()
                    {
                        break format!("Сохранено в {}", dst.display());
                    }
                    drop(output);
                    let _ = std::fs::remove_file(&dst);
                }
                break "Не удалось сохранить файл. Проверь имя и права на папку.".into();
            }
            _ => break "Ошибка конвертации. Проверь исходный файл.".into(),
        }
    };
    let _ = std::fs::remove_file(temp);
    msg
}
pub fn dialog(app: &mut App, ui: &mut egui::Ui, info: &TrackInfo) {
    let p = app.palette;
    let id = egui::Id::unique("local-export");
    theme::text(ui, "SHY Media", theme::bold(23.), p.text);
    theme::text(
        ui,
        format!("{}  {}", info.artist, info.title),
        theme::medium(14.),
        p.secondary,
    );
    ui.add_space(12.);
    if let Some(job) = ui.ctx().data(|d| d.get_temp::<Job>(id)) {
        let result = job.done.lock().unwrap().clone();
        if let Some(msg) = result {
            if msg.starts_with("Сохранено в ")
                && let Some(path) = job.folder
                && theme::pill_button(ui, &p, "Открыть папку", false).clicked()
            {
                app.actions.push(Action::OpenDownloadFolder(path));
            }
            ui.label(msg);
            if theme::pill_button(ui, &p, "Готово", true).clicked() {
                ui.ctx().data_mut(|d| d.remove::<Job>(id));
                app.actions.push(Action::CloseDialog);
            }
        } else {
            ui.label("Экспорт файла…");
            if theme::pill_button(ui, &p, "Отменить", false).clicked() {
                job.cancel.store(true, Ordering::Release);
            }
        }
        return;
    }
    let mut tags = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(id.with("tags")))
        .unwrap_or(false);
    if !info.title.is_empty()
        && ui
            .checkbox(&mut tags, "Добавить данные трека и доступную обложку")
            .changed()
    {
        ui.ctx().data_mut(|d| d.insert_temp(id.with("tags"), tags));
    }
    quality(app, ui);
    ui.add_space(12.);
    if theme::pill_button(ui, &p, "Выбрать локальный файл", true).clicked()
        && let Some(src) = rfd::FileDialog::new()
            .add_filter(
                "Аудио",
                &["wav", "flac", "mp3", "ogg", "m4a", "aac", "opus"],
            )
            .pick_file()
    {
        let q = app.settings.shy_quality;
        let ext = if q == 0 { "m4a" } else { "mp3" };
        let filename = format!(
            "{} - SHY.{ext}",
            src.file_stem().unwrap_or_default().to_string_lossy()
        );
        if let Some(dst) = rfd::FileDialog::new()
            .set_file_name(filename)
            .add_filter(ext, &[ext])
            .save_file()
        {
            let job = Job {
                folder: dst.parent().map(PathBuf::from),
                ..Default::default()
            };
            ui.ctx().data_mut(|d| d.insert_temp(id, job.clone()));
            let ctx = ui.ctx().clone();
            let mut info = info.clone();
            if !tags {
                info.title.clear();
                info.album.clear();
                info.artist.clear();
                info.cover = None;
            }
            std::thread::spawn(move || {
                let msg = export(src, dst.with_extension(ext), q, info, &job);
                *job.done.lock().unwrap() = Some(msg);
                ctx.request_repaint();
            });
        }
    }
}

pub(super) fn quality(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette;
    ui.horizontal_wrapped(|ui| {
        for q in [320, 256, 192, 128, 0] {
            let label = if q == 0 {
                "M4A".into()
            } else {
                format!("MP3 {q}")
            };
            if theme::pill_button(ui, &p, &label, q == app.settings.shy_quality).clicked() {
                app.settings.shy_quality = q;
                app.actions.push(Action::SettingsChanged);
            }
        }
    });
}
