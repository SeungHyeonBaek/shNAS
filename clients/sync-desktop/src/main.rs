#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Local, Utc};
use eframe::egui;
use shnas_sync_desktop::{
    APP_NAME, AppPaths, DesktopConfig, InstanceLock, SyncProfile, acquire_instance_lock, app_paths,
    auto_start_enabled, command_for, configure_auto_start, find_sync_cli, normalize_remote_path,
    normalize_server, rotate_log,
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use uuid::Uuid;

const TRAY_SHOW: &str = "shnas.show";
const TRAY_SYNC: &str = "shnas.sync";
const TRAY_OPEN: &str = "shnas.open";
const TRAY_QUIT: &str = "shnas.quit";

#[derive(Clone, Debug, Default)]
struct ProfileStatus {
    phase: String,
    last_started: Option<DateTime<Utc>>,
    last_finished: Option<DateTime<Utc>>,
    last_error: Option<String>,
    /// Most of the folder would be deleted, so nothing was done.
    held: bool,
}

enum WorkerCommand {
    Reload(DesktopConfig),
    SyncNow(Uuid),
    SyncDeleting(Uuid),
}

/// What the sync client answers when `--delete` would take most of the folder.
const MASS_DELETION: i32 = 3;

struct SyncWorker {
    tx: Sender<WorkerCommand>,
    statuses: Arc<Mutex<HashMap<Uuid, ProfileStatus>>>,
    shutdown: Arc<AtomicBool>,
    cancelled: Arc<Mutex<HashSet<Uuid>>>,
    active: Arc<Mutex<Option<Uuid>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SyncWorker {
    fn start(config: DesktopConfig, cli: PathBuf, log_file: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let statuses = Arc::new(Mutex::new(HashMap::new()));
        let statuses_thread = Arc::clone(&statuses);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_thread = Arc::clone(&shutdown);
        let cancelled = Arc::new(Mutex::new(HashSet::new()));
        let cancelled_thread = Arc::clone(&cancelled);
        let active = Arc::new(Mutex::new(None));
        let active_thread = Arc::clone(&active);
        let handle = thread::spawn(move || {
            worker_loop(
                config,
                cli,
                log_file,
                rx,
                statuses_thread,
                shutdown_thread,
                cancelled_thread,
                active_thread,
            )
        });
        Self {
            tx,
            statuses,
            shutdown,
            cancelled,
            active,
            handle: Some(handle),
        }
    }

    fn reload(&self, config: DesktopConfig) {
        if let Ok(mut cancelled) = self.cancelled.lock() {
            let retained: HashSet<_> = config
                .profiles
                .iter()
                .filter(|profile| profile.paused)
                .map(|profile| profile.id)
                .collect();
            *cancelled = retained;
        }
        let _ = self.tx.send(WorkerCommand::Reload(config));
    }

    fn sync_now(&self, id: Uuid) {
        let _ = self.tx.send(WorkerCommand::SyncNow(id));
    }

    fn sync_deleting(&self, id: Uuid) {
        let _ = self.tx.send(WorkerCommand::SyncDeleting(id));
    }

    fn snapshot(&self) -> HashMap<Uuid, ProfileStatus> {
        self.statuses.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn cancel(&self, id: Uuid) {
        if let Ok(mut cancelled) = self.cancelled.lock() {
            cancelled.insert(id);
        }
    }
}

impl Drop for SyncWorker {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn clean_error(raw: &str) -> String {
    let mut value: String = raw
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(1000)
        .collect();
    value = value.trim().to_owned();
    if value.is_empty() {
        value = "알 수 없는 오류".into();
    }
    value
}

fn update_status(
    statuses: &Arc<Mutex<HashMap<Uuid, ProfileStatus>>>,
    id: Uuid,
    update: impl FnOnce(&mut ProfileStatus),
) {
    if let Ok(mut all) = statuses.lock() {
        update(all.entry(id).or_default());
    }
}

fn append_log_header(file: &mut File, profile: &SyncProfile) {
    use std::io::Write;
    let _ = writeln!(
        file,
        "\n[{}] sync start: {} ({})",
        Local::now().to_rfc3339(),
        profile.name,
        profile.local.display()
    );
}

fn run_sync_process(
    cli: &Path,
    profile: &SyncProfile,
    log_file: &Path,
    shutdown: &AtomicBool,
    cancelled: &Mutex<HashSet<Uuid>>,
    any_deletion: bool,
) -> Result<bool> {
    let mut log = rotate_log(log_file)?;
    append_log_header(&mut log, profile);
    let stdout = log.try_clone()?;
    let stderr = log.try_clone()?;
    let mut child = command_for(cli, &profile.sync_args(any_deletion))
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .context("동기화 프로세스를 시작하지 못했습니다")?;
    loop {
        let profile_cancelled = cancelled
            .lock()
            .map(|values| values.contains(&profile.id))
            .unwrap_or(true);
        if shutdown.load(Ordering::Acquire) || profile_cancelled {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("앱 종료로 동기화를 중지했습니다"));
        }
        if let Some(status) = child.try_wait()? {
            if status.success() || status.code() == Some(MASS_DELETION) {
                return Ok(!status.success());
            }
            return Err(anyhow!("동기화 프로세스가 실패했습니다 ({status})"));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn worker_loop(
    mut config: DesktopConfig,
    cli: PathBuf,
    log_file: PathBuf,
    rx: Receiver<WorkerCommand>,
    statuses: Arc<Mutex<HashMap<Uuid, ProfileStatus>>>,
    shutdown: Arc<AtomicBool>,
    cancelled: Arc<Mutex<HashSet<Uuid>>>,
    active: Arc<Mutex<Option<Uuid>>>,
) {
    let mut due = HashMap::<Uuid, Instant>::new();
    let mut deleting = HashSet::<Uuid>::new();
    for profile in &config.profiles {
        due.insert(profile.id, Instant::now() + Duration::from_secs(2));
    }
    while !shutdown.load(Ordering::Acquire) {
        while let Ok(command) = rx.try_recv() {
            match command {
                WorkerCommand::Reload(next) => {
                    let valid: HashSet<_> = next.profiles.iter().map(|p| p.id).collect();
                    due.retain(|id, _| valid.contains(id));
                    if let Ok(mut values) = statuses.lock() {
                        values.retain(|id, _| valid.contains(id));
                    }
                    for profile in &next.profiles {
                        due.entry(profile.id).or_insert_with(Instant::now);
                    }
                    config = next;
                }
                WorkerCommand::SyncNow(id) => {
                    due.insert(id, Instant::now());
                }
                WorkerCommand::SyncDeleting(id) => {
                    deleting.insert(id);
                    due.insert(id, Instant::now());
                }
            }
        }
        let now = Instant::now();
        let next = config
            .profiles
            .iter()
            .filter(|p| !p.paused)
            .filter(|p| due.get(&p.id).is_some_and(|at| *at <= now))
            .min_by_key(|p| due.get(&p.id).copied())
            .cloned();
        let Some(profile) = next else {
            thread::sleep(Duration::from_millis(250));
            continue;
        };
        update_status(&statuses, profile.id, |status| {
            status.phase = "동기화 중".into();
            status.last_started = Some(Utc::now());
            status.last_error = None;
            status.held = false;
        });
        if let Ok(mut current) = active.lock() {
            *current = Some(profile.id);
        }
        let any_deletion = deleting.remove(&profile.id);
        let result = run_sync_process(
            &cli,
            &profile,
            &log_file,
            &shutdown,
            &cancelled,
            any_deletion,
        );
        if let Ok(mut current) = active.lock() {
            *current = None;
        }
        update_status(&statuses, profile.id, |status| {
            status.last_finished = Some(Utc::now());
            match result {
                Ok(true) => {
                    status.phase = "확인 필요".into();
                    status.held = true;
                    status.last_error = Some(
                        "폴더의 파일이 대부분 지워질 상황이라 멈췄습니다. 아무것도 지우지 않았습니다. 외장 디스크가 연결돼 있는지, 폴더가 맞는지 확인하세요."
                            .into(),
                    );
                }
                Ok(false) => {
                    status.phase = "최신 상태".into();
                    status.last_error = None;
                }
                Err(error) => {
                    status.phase = "확인 필요".into();
                    status.last_error = Some(clean_error(&error.to_string()));
                }
            }
        });
        due.insert(
            profile.id,
            Instant::now() + Duration::from_secs(profile.interval_seconds),
        );
    }
}

#[derive(Clone)]
enum TaskSuccess {
    Paired(SyncProfile, DesktopConfig),
    Unpaired(Uuid, DesktopConfig, Option<String>),
    PauseChanged(Uuid, bool),
    AutoStart(bool),
}

struct TaskResult {
    key: String,
    result: Result<TaskSuccess, String>,
}

#[derive(Default)]
struct DraftProfile {
    name: String,
    server: String,
    local: String,
    remote_path: String,
    direction: String,
    delete: bool,
    interval_seconds: u64,
    bandwidth_kbps: u64,
}

impl DraftProfile {
    fn with_defaults() -> Self {
        Self {
            name: default_device_name(),
            server: String::new(),
            local: default_sync_folder().display().to_string(),
            remote_path: String::new(),
            direction: "two-way".into(),
            delete: false,
            interval_seconds: 60,
            bandwidth_kbps: 0,
        }
    }
}

fn default_device_name() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let value: String = value
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect();
            if !value.is_empty() {
                return value;
            }
        }
    }
    "내 컴퓨터".into()
}

fn default_sync_folder() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|d| d.document_dir().map(|p| p.join("shNAS")))
        .unwrap_or_else(|| PathBuf::from("shNAS"))
}

struct DesktopApp {
    config: DesktopConfig,
    paths: AppPaths,
    cli: PathBuf,
    worker: SyncWorker,
    task_tx: Sender<TaskResult>,
    task_rx: Receiver<TaskResult>,
    busy: HashSet<String>,
    draft: DraftProfile,
    adding: bool,
    message: Option<(bool, String)>,
    selected: Option<Uuid>,
    background: bool,
    quitting: bool,
    _instance_lock: InstanceLock,
    _tray: Option<TrayIcon>,
}

impl DesktopApp {
    fn new(
        config: DesktopConfig,
        paths: AppPaths,
        cli: PathBuf,
        background: bool,
        instance_lock: InstanceLock,
        tray: Option<TrayIcon>,
    ) -> Self {
        let worker = SyncWorker::start(config.clone(), cli.clone(), paths.log_file.clone());
        let (task_tx, task_rx) = mpsc::channel();
        let selected = config.profiles.first().map(|p| p.id);
        Self {
            adding: config.profiles.is_empty(),
            config,
            paths,
            cli,
            worker,
            task_tx,
            task_rx,
            busy: HashSet::new(),
            draft: DraftProfile::with_defaults(),
            message: None,
            selected,
            background,
            quitting: false,
            _instance_lock: instance_lock,
            _tray: tray,
        }
    }

    fn persist(&mut self) -> bool {
        match self.config.save(&self.paths.config_file) {
            Ok(()) => {
                self.worker.reload(self.config.clone());
                true
            }
            Err(error) => {
                self.message = Some((false, clean_error(&error.to_string())));
                false
            }
        }
    }

    fn spawn_task<F>(&mut self, key: String, ctx: egui::Context, task: F)
    where
        F: FnOnce() -> Result<TaskSuccess> + Send + 'static,
    {
        if !self.busy.is_empty() {
            self.message = Some((false, "다른 설정 작업이 끝날 때까지 기다려 주세요".into()));
            return;
        }
        if !self.busy.insert(key.clone()) {
            return;
        }
        let tx = self.task_tx.clone();
        thread::spawn(move || {
            let result = task().map_err(|e| clean_error(&e.to_string()));
            let _ = tx.send(TaskResult { key, result });
            ctx.request_repaint();
        });
    }

    fn start_pairing(&mut self, ctx: &egui::Context) {
        if let Err(error) = normalize_server(&self.draft.server)
            .and_then(|_| normalize_remote_path(&self.draft.remote_path).map(|_| ()))
        {
            self.message = Some((false, clean_error(&error.to_string())));
            return;
        }
        let local = PathBuf::from(self.draft.local.trim());
        if !local.exists() {
            if let Err(error) = std::fs::create_dir_all(&local) {
                self.message = Some((false, format!("폴더를 만들 수 없습니다: {error}")));
                return;
            }
        }
        let profile = match SyncProfile::new(
            &self.draft.name,
            &self.draft.server,
            &local,
            &self.draft.remote_path,
            &self.draft.direction,
            self.draft.delete,
            self.draft.interval_seconds,
            self.draft.bandwidth_kbps,
        ) {
            Ok(profile) => profile,
            Err(error) => {
                self.message = Some((false, clean_error(&error.to_string())));
                return;
            }
        };
        if self
            .config
            .profiles
            .iter()
            .any(|p| p.local == profile.local)
        {
            self.message = Some((false, "이미 등록된 로컬 폴더입니다".into()));
            return;
        }
        let cli = self.cli.clone();
        let config_path = self.paths.config_file.clone();
        let mut next_config = self.config.clone();
        next_config.profiles.push(profile.clone());
        self.message = Some((true, "브라우저에서 이 기기를 승인하세요…".into()));
        self.spawn_task("pair".into(), ctx.clone(), move || {
            let output = command_for(&cli, &profile.pair_args())
                .stdin(Stdio::null())
                .output()
                .context("페어링 프로세스를 시작하지 못했습니다")?;
            if !output.status.success() {
                let detail = String::from_utf8_lossy(&output.stderr);
                return Err(anyhow!("페어링 실패: {}", clean_error(&detail)));
            }
            if let Err(save_error) = next_config.save(&config_path) {
                let rollback = command_for(&cli, &profile.unpair_args())
                    .stdin(Stdio::null())
                    .output();
                let rollback_ok = rollback.is_ok_and(|output| output.status.success());
                if rollback_ok {
                    return Err(anyhow!("연결 설정을 저장하지 못해 새 기기 토큰을 자동 폐기했습니다: {save_error}"));
                }
                return Err(anyhow!("연결 설정 저장과 자동 토큰 폐기가 모두 실패했습니다. 같은 폴더에서 연결 해제를 실행해야 합니다: {save_error}"));
            }
            Ok(TaskSuccess::Paired(profile, next_config))
        });
    }

    fn unpair(&mut self, profile: SyncProfile, ctx: &egui::Context) {
        if !self.busy.is_empty() {
            self.message = Some((false, "다른 설정 작업이 끝날 때까지 기다려 주세요".into()));
            return;
        }
        let key = format!("unpair:{}", profile.id);
        self.worker.cancel(profile.id);
        let active = Arc::clone(&self.worker.active);
        let cli = self.cli.clone();
        let config_path = self.paths.config_file.clone();
        let mut next_config = self.config.clone();
        next_config
            .profiles
            .retain(|candidate| candidate.id != profile.id);
        self.spawn_task(key, ctx.clone(), move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if active
                    .lock()
                    .map(|current| *current != Some(profile.id))
                    .unwrap_or(false)
                {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            if active
                .lock()
                .map(|current| *current == Some(profile.id))
                .unwrap_or(true)
            {
                return Err(anyhow!(
                    "실행 중인 동기화를 중지하지 못해 연결 해제를 취소했습니다"
                ));
            }
            let output = command_for(&cli, &profile.unpair_args())
                .stdin(Stdio::null())
                .output()
                .context("페어링 해제 프로세스를 시작하지 못했습니다")?;
            if !output.status.success() {
                return Err(anyhow!(
                    "페어링 해제 실패: {}",
                    clean_error(&String::from_utf8_lossy(&output.stderr))
                ));
            }
            let warning = next_config
                .save(&config_path)
                .err()
                .map(|error| format!("토큰은 폐기했지만 설정 파일 정리는 실패했습니다: {error}"));
            Ok(TaskSuccess::Unpaired(profile.id, next_config, warning))
        });
    }

    fn change_pause(&mut self, profile: SyncProfile, paused: bool, ctx: &egui::Context) {
        if !self.busy.is_empty() {
            self.message = Some((false, "다른 설정 작업이 끝날 때까지 기다려 주세요".into()));
            return;
        }
        if paused {
            self.worker.cancel(profile.id);
        }
        let key = format!("pause:{}", profile.id);
        let cli = self.cli.clone();
        self.spawn_task(key, ctx.clone(), move || {
            let args = vec![
                "--local".into(),
                profile.local.display().to_string(),
                if paused { "--pause" } else { "--resume" }.into(),
            ];
            let output = command_for(&cli, &args).stdin(Stdio::null()).output()?;
            if !output.status.success() {
                return Err(anyhow!(
                    "상태 변경 실패: {}",
                    clean_error(&String::from_utf8_lossy(&output.stderr))
                ));
            }
            Ok(TaskSuccess::PauseChanged(profile.id, paused))
        });
    }

    fn toggle_auto_start(&mut self, enabled: bool, ctx: &egui::Context) {
        self.spawn_task("autostart".into(), ctx.clone(), move || {
            Ok(TaskSuccess::AutoStart(configure_auto_start(enabled)?))
        });
    }

    fn handle_tasks(&mut self) {
        while let Ok(task) = self.task_rx.try_recv() {
            self.busy.remove(&task.key);
            match task.result {
                Err(error) => self.message = Some((false, error)),
                Ok(TaskSuccess::Paired(profile, config)) => {
                    self.selected = Some(profile.id);
                    self.config = config;
                    self.worker.reload(self.config.clone());
                    self.adding = false;
                    self.draft = DraftProfile::with_defaults();
                    self.message = Some((true, "기기가 안전하게 연결되었습니다".into()));
                }
                Ok(TaskSuccess::Unpaired(_id, config, warning)) => {
                    self.config = config;
                    self.selected = self.config.profiles.first().map(|p| p.id);
                    self.worker.reload(self.config.clone());
                    self.message = Some(match warning {
                        Some(warning) => (false, warning),
                        None => (true, "기기 토큰을 폐기하고 폴더 연결을 해제했습니다".into()),
                    });
                }
                Ok(TaskSuccess::PauseChanged(id, paused)) => {
                    if let Some(profile) = self.config.profiles.iter_mut().find(|p| p.id == id) {
                        profile.paused = paused;
                    }
                    if self.persist() {
                        self.message = Some((
                            true,
                            if paused {
                                "동기화를 일시정지했습니다"
                            } else {
                                "동기화를 다시 시작했습니다"
                            }
                            .into(),
                        ));
                    }
                }
                Ok(TaskSuccess::AutoStart(enabled)) => {
                    self.config.start_on_login = enabled;
                    if self.persist() {
                        self.message = Some((
                            true,
                            if enabled {
                                "로그인 시 자동 시작을 켰습니다"
                            } else {
                                "로그인 시 자동 시작을 껐습니다"
                            }
                            .into(),
                        ));
                    }
                }
            }
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.as_ref() {
                TRAY_SHOW => {
                    self.background = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TRAY_SYNC => {
                    for profile in &self.config.profiles {
                        if !profile.paused {
                            self.worker.sync_now(profile.id);
                        }
                    }
                }
                TRAY_OPEN => {
                    if let Some(profile) = self
                        .selected
                        .and_then(|id| self.config.profiles.iter().find(|p| p.id == id))
                    {
                        let _ = open::that(&profile.local);
                    }
                }
                TRAY_QUIT => {
                    if self.busy.is_empty() {
                        self.quitting = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        self.background = false;
                        self.message =
                            Some((false, "보안 설정 작업이 끝난 뒤 종료할 수 있습니다".into()));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                _ => {}
            }
        }
    }

    fn setup_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("새 동기화 폴더 연결");
        ui.label("토큰이나 비밀번호를 입력할 필요 없이 브라우저에서 기기를 승인합니다.");
        ui.add_space(10.0);
        egui::Grid::new("new-profile")
            .num_columns(2)
            .spacing([12.0, 10.0])
            .show(ui, |ui| {
                ui.label("이름");
                ui.text_edit_singleline(&mut self.draft.name);
                ui.end_row();
                ui.label("shNAS 주소");
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.server)
                        .hint_text("https://nas.example"),
                );
                ui.end_row();
                ui.label("로컬 폴더");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.draft.local).desired_width(330.0));
                    if ui.button("선택…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_folder() {
                            self.draft.local = path.display().to_string();
                        }
                    }
                });
                ui.end_row();
                ui.label("원격 하위 폴더");
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.remote_path)
                        .hint_text("비우면 홈 전체"),
                );
                ui.end_row();
                ui.label("방향");
                egui::ComboBox::from_id_salt("direction")
                    .selected_text(match self.draft.direction.as_str() {
                        "pull" => "NAS → 컴퓨터",
                        "push" => "컴퓨터 → NAS",
                        _ => "양방향",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.draft.direction, "two-way".into(), "양방향");
                        ui.selectable_value(
                            &mut self.draft.direction,
                            "pull".into(),
                            "NAS → 컴퓨터",
                        );
                        ui.selectable_value(
                            &mut self.draft.direction,
                            "push".into(),
                            "컴퓨터 → NAS",
                        );
                    });
                ui.end_row();
                ui.label("주기(초)");
                ui.add(egui::DragValue::new(&mut self.draft.interval_seconds).range(10..=86_400));
                ui.end_row();
                ui.label("대역폭(Kbps)");
                ui.add(egui::DragValue::new(&mut self.draft.bandwidth_kbps).range(0..=10_000_000));
                ui.end_row();
                ui.label("삭제 동기화");
                ui.checkbox(&mut self.draft.delete, "원본 삭제를 반대편에도 적용");
                ui.end_row();
            });
        if self.draft.delete {
            ui.colored_label(
                egui::Color32::from_rgb(230, 145, 60),
                "삭제 동기화는 양쪽 파일을 제거할 수 있습니다.",
            );
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let pairing = self.busy.contains("pair");
            if ui
                .add_enabled(
                    !pairing,
                    egui::Button::new(if pairing {
                        "승인 대기 중…"
                    } else {
                        "브라우저에서 연결"
                    }),
                )
                .clicked()
            {
                self.start_pairing(ctx);
            }
            if !pairing && !self.config.profiles.is_empty() && ui.button("취소").clicked() {
                self.adding = false;
            }
        });
    }

    fn profile_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let statuses = self.worker.snapshot();
        ui.horizontal(|ui| {
            ui.heading("동기화 폴더");
            if ui.button("＋ 폴더 연결").clicked() {
                self.adding = true;
            }
        });
        ui.add_space(8.0);
        let profiles = self.config.profiles.clone();
        for profile in profiles {
            let selected = self.selected == Some(profile.id);
            egui::Frame::group(ui.style())
                .fill(if selected {
                    ui.visuals().faint_bg_color
                } else {
                    egui::Color32::TRANSPARENT
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.selectable_label(selected, &profile.name).clicked() {
                            self.selected = Some(profile.id);
                        }
                        ui.label(if profile.paused {
                            "일시정지"
                        } else {
                            statuses
                                .get(&profile.id)
                                .map(|s| s.phase.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("대기 중")
                        });
                    });
                    ui.label(profile.local.display().to_string());
                    ui.small(format!(
                        "{} · {} · {}초",
                        profile.server,
                        if profile.direction == "two-way" {
                            "양방향"
                        } else if profile.direction == "pull" {
                            "NAS → 컴퓨터"
                        } else {
                            "컴퓨터 → NAS"
                        },
                        profile.interval_seconds
                    ));
                    if let Some(status) = statuses.get(&profile.id) {
                        if let Some(finished) = status.last_finished {
                            ui.small(format!(
                                "마지막 완료: {}",
                                finished.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S")
                            ));
                        }
                        if let Some(error) = &status.last_error {
                            ui.colored_label(egui::Color32::from_rgb(225, 90, 90), error);
                        }
                        if status.held
                            && ui
                                .button("정말 지운 것이 맞음: 반대편에서도 삭제")
                                .clicked()
                        {
                            self.worker.sync_deleting(profile.id);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(!profile.paused, egui::Button::new("지금 동기화"))
                            .clicked()
                        {
                            self.worker.sync_now(profile.id);
                        }
                        if ui
                            .button(if profile.paused {
                                "다시 시작"
                            } else {
                                "일시정지"
                            })
                            .clicked()
                        {
                            self.change_pause(profile.clone(), !profile.paused, ctx);
                        }
                        if ui.button("폴더 열기").clicked() {
                            let _ = open::that(&profile.local);
                        }
                        if ui.button("웹 열기").clicked() {
                            let _ = open::that(&profile.server);
                        }
                        if ui
                            .add_enabled(
                                !self.busy.contains(&format!("unpair:{}", profile.id)),
                                egui::Button::new("연결 해제"),
                            )
                            .clicked()
                        {
                            self.unpair(profile.clone(), ctx);
                        }
                    });
                });
            ui.add_space(6.0);
        }
        ui.separator();
        ui.horizontal(|ui| {
            let mut auto = self.config.start_on_login;
            if ui.checkbox(&mut auto, "로그인 시 자동 시작").changed() {
                self.toggle_auto_start(auto, ctx);
            }
            if ui.button("로그 열기").clicked() {
                let _ = open::that(&self.paths.log_file);
            }
        });
    }
}

impl eframe::App for DesktopApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_tasks();
        self.handle_tray(ctx);
        if self.background {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.background = false;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.message = Some((true, "shNAS Sync는 알림 영역에서 계속 실행됩니다".into()));
        }
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("shNAS Sync");
                ui.label("안전한 파일 동기화");
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some((ok, message)) = &self.message {
                ui.colored_label(
                    if *ok {
                        egui::Color32::from_rgb(104, 190, 110)
                    } else {
                        egui::Color32::from_rgb(225, 90, 90)
                    },
                    message,
                );
                ui.add_space(6.0);
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.adding {
                    self.setup_ui(ui, ctx);
                } else {
                    self.profile_ui(ui, ctx);
                }
            });
        });
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn tray_icon() -> Result<Icon> {
    let image = image::load_from_memory(include_bytes!("../../../web/icon-512.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).map_err(|e| anyhow!(e.to_string()))
}

fn build_tray(icon: Icon) -> Result<TrayIcon> {
    let menu = Menu::new();
    let show = MenuItem::with_id(TRAY_SHOW, "shNAS Sync 열기", true, None);
    let sync = MenuItem::with_id(TRAY_SYNC, "모두 지금 동기화", true, None);
    let open = MenuItem::with_id(TRAY_OPEN, "선택한 폴더 열기", true, None);
    let separator = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(TRAY_QUIT, "종료", true, None);
    menu.append_items(&[&show, &sync, &open, &separator, &quit])?;
    TrayIconBuilder::new()
        .with_tooltip(APP_NAME)
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()
        .map_err(Into::into)
}

#[cfg(target_os = "linux")]
fn setup_tray() -> Result<Option<TrayIcon>> {
    let icon = tray_icon()?;
    thread::spawn(move || {
        if gtk::init().is_ok() {
            if let Ok(tray) = build_tray(icon) {
                let _keep_alive = tray;
                gtk::main();
            }
        }
    });
    Ok(None)
}

#[cfg(not(target_os = "linux"))]
fn setup_tray() -> Result<Option<TrayIcon>> {
    build_tray(tray_icon()?).map(Some)
}

fn main() -> Result<()> {
    let background = std::env::args().skip(1).any(|arg| arg == "--background");
    let paths = app_paths()?;
    let instance_lock = acquire_instance_lock(&paths.lock_file)?;
    let mut config = DesktopConfig::load(&paths.config_file)?;
    if let Ok(enabled) = auto_start_enabled() {
        config.start_on_login = enabled;
    }
    let cli = find_sync_cli()?;
    let tray = setup_tray()?;
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../web/icon-512.png"))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([720.0, 620.0])
            .with_min_inner_size([560.0, 460.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |_cc| {
            Ok(Box::new(DesktopApp::new(
                config,
                paths,
                cli,
                background,
                instance_lock,
                tray,
            )))
        }),
    )
    .map_err(|error| anyhow!(error.to_string()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn active_sync_process_is_killed_when_profile_is_cancelled() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("fake-sync");
        std::fs::write(&script, b"#!/bin/sh\nwhile :; do :; done\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let profile = SyncProfile::new(
            "cancel-test",
            "https://nas.example",
            temp.path(),
            "",
            "two-way",
            false,
            60,
            0,
        )
        .unwrap();
        let cancelled = Arc::new(Mutex::new(HashSet::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let cancelled_task = Arc::clone(&cancelled);
        let shutdown_task = Arc::clone(&shutdown);
        let profile_task = profile.clone();
        let log = temp.path().join("sync.log");
        let started = Instant::now();
        let handle = thread::spawn(move || {
            run_sync_process(
                &script,
                &profile_task,
                &log,
                &shutdown_task,
                &cancelled_task,
                false,
            )
        });
        thread::sleep(Duration::from_millis(250));
        cancelled.lock().unwrap().insert(profile.id);
        let result = handle.join().unwrap();
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_run_that_would_empty_the_folder_is_held_until_it_is_allowed() {
        let temp = tempfile::tempdir().unwrap();
        let script = temp.path().join("fake-sync");
        std::fs::write(
            &script,
            b"#!/bin/sh\ncase \" $* \" in *' --allow-mass-delete '*) exit 0;; *' --delete '*) exit 3;; esac\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let profile = |delete| {
            SyncProfile::new(
                "held",
                "https://nas.example",
                temp.path(),
                "",
                "two-way",
                delete,
                60,
                0,
            )
            .unwrap()
        };
        let log = temp.path().join("sync.log");
        let run = |delete, any| {
            run_sync_process(
                &script,
                &profile(delete),
                &log,
                &AtomicBool::new(false),
                &Mutex::new(HashSet::new()),
                any,
            )
        };
        assert!(run(true, false).unwrap());
        assert!(!run(true, true).unwrap());
        assert!(run(false, true).is_err());
    }
}
