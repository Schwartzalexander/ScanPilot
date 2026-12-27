//! Portable Windows integration. UI work is delivered through the event channel.
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
    time::Duration,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    OpenInbox,
    Pause,
    Refresh,
    Settings,
    History,
    Exit,
}

struct GuiActivation {
    hwnd: Option<isize>,
    repaint: Box<dyn Fn() + Send + Sync>,
}

static GUI_ACTIVATION: Mutex<Option<Arc<GuiActivation>>> = Mutex::new(None);

/// Keeps native activation registered only while its GUI context is alive.
pub struct GuiActivationGuard(Arc<GuiActivation>);

pub fn install_gui_activation(
    hwnd: Option<isize>,
    repaint: impl Fn() + Send + Sync + 'static,
) -> GuiActivationGuard {
    let activation = Arc::new(GuiActivation {
        hwnd,
        repaint: Box::new(repaint),
    });
    *GUI_ACTIVATION.lock().unwrap_or_else(|e| e.into_inner()) = Some(activation.clone());
    GuiActivationGuard(activation)
}

impl Drop for GuiActivationGuard {
    fn drop(&mut self) {
        let mut current = GUI_ACTIVATION.lock().unwrap_or_else(|e| e.into_inner());
        if current.as_ref().is_some_and(|a| Arc::ptr_eq(a, &self.0)) {
            *current = None;
        }
    }
}

fn wake_gui(reveal: bool) {
    // Never invoke a GUI callback under the registration lock.
    let activation = GUI_ACTIVATION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(activation) = activation {
        if reveal {
            restore_native_window(activation.hwnd);
        }
        (activation.repaint)();
    }
}

pub fn restore_main_window() {
    wake_gui(true);
}

#[cfg(windows)]
fn restore_native_window(hwnd: Option<isize>) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindowAsync(hwnd: isize, command: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
    }
    if let Some(hwnd) = hwnd {
        // SAFETY: verify the borrowed HWND still belongs to this process before use.
        // SW_SHOW preserves maximized windows; SW_RESTORE is only for minimized ones.
        unsafe {
            let mut pid = 0;
            if GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == std::process::id() {
                ShowWindowAsync(hwnd, if IsIconic(hwnd) != 0 { 9 } else { 5 });
                SetForegroundWindow(hwnd);
            }
        }
    }
}

#[cfg(not(windows))]
fn restore_native_window(_: Option<isize>) {}

fn dispatch_tray(sender: &Sender<TrayCommand>, command: TrayCommand) {
    let reveal = matches!(
        command,
        TrayCommand::Open | TrayCommand::Settings | TrayCommand::History | TrayCommand::Exit
    );
    if sender.send(command).is_ok() {
        wake_gui(reveal);
    }
}

pub struct TrayHandle {
    _icon: TrayIcon,
    pause: MenuItem,
    items: Vec<(MenuItem, TrayCommand)>,
}

impl TrayHandle {
    /// Call on the native GUI event-loop thread and keep alive for the app lifetime.
    pub fn new(sender: Sender<TrayCommand>) -> Result<Self> {
        let menu = Menu::new();
        let items = [
            ("Open Document Inbox", TrayCommand::Open),
            ("Open Scan Folder", TrayCommand::OpenInbox),
            ("Pause Monitoring", TrayCommand::Pause),
            ("Refresh Directory Index", TrayCommand::Refresh),
            ("Settings", TrayCommand::Settings),
            ("Processing History", TrayCommand::History),
            ("Exit", TrayCommand::Exit),
        ];
        let mut routes = Vec::new();
        let mut pause = None;
        let mut localized_items = Vec::new();
        for (text, command) in items {
            let item = MenuItem::new(text, true, None);
            menu.append(&item)?;
            tracing::info!("Tray route {command:?}: {}", item.id().0);
            routes.push((item.id().clone(), command.clone()));
            localized_items.push((item.clone(), command.clone()));
            if command == TrayCommand::Pause {
                pause = Some(item);
            }
        }
        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some((_, command)) = routes.iter().find(|(id, _)| *id == event.id) {
                dispatch_tray(&menu_sender, command.clone());
            }
        }));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                dispatch_tray(&sender, TrayCommand::Open);
            }
        }));
        let image =
            image::load_from_memory(include_bytes!("../assets/scanpilot.png"))?.into_rgba8();
        let (width, height) = image.dimensions();
        let icon = Icon::from_rgba(image.into_raw(), width, height)?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("ScanPilot")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self {
            _icon: icon,
            pause: pause.context("Missing pause menu item")?,
            items: localized_items,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause.set_text(crate::ui_text::tr(if paused {
            "Resume Monitoring"
        } else {
            "Pause Monitoring"
        }));
    }

    pub fn set_language(&self, language: &str, paused: bool) {
        crate::ui_text::set_language(language);
        for (item, command) in &self.items {
            let text = match command {
                TrayCommand::Open => "Open Document Inbox",
                TrayCommand::OpenInbox => "Open Scan Folder",
                TrayCommand::Pause => {
                    if paused {
                        "Resume Monitoring"
                    } else {
                        "Pause Monitoring"
                    }
                }
                TrayCommand::Refresh => "Refresh Directory Index",
                TrayCommand::Settings => "Settings",
                TrayCommand::History => "Processing History",
                TrayCommand::Exit => "Exit",
            };
            item.set_text(crate::ui_text::tr(text));
        }
    }
}

/// A named Windows mutex and loopback listener own the instance lifetime.
/// Only focus/document commands are accepted; IPC cannot move files or run commands.
pub struct SingleInstance {
    #[cfg(windows)]
    _mutex: Option<InstanceMutex>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl SingleInstance {
    pub fn acquire() -> Result<Option<Self>> {
        Self::acquire_with_activation(activation_from_args())
    }

    pub fn acquire_with_activation(document: Option<String>) -> Result<Option<Self>> {
        #[cfg(windows)]
        let mutex = InstanceMutex::create()?;
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 47639);
        let mut instance = Self::acquire_at_address(document, address)?;
        #[cfg(windows)]
        if let Some(instance) = instance.as_mut() {
            instance._mutex = Some(mutex);
        }
        Ok(instance)
    }

    fn acquire_at_address(document: Option<String>, address: SocketAddrV4) -> Result<Option<Self>> {
        let listener = match TcpListener::bind(address) {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                let mut stream = TcpStream::connect_timeout(&address.into(), Duration::from_secs(2))
                    .context("ScanPilot activation port is occupied, but the existing instance is unreachable")?;
                stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                let request = document
                    .filter(|id| !id.is_empty())
                    .map_or_else(|| "OPEN".to_owned(), |id| format!("DOC:{id}"));
                stream.write_all(request.as_bytes())?;
                stream.shutdown(std::net::Shutdown::Write)?;
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut reply = [0; 2];
                stream
                    .read_exact(&mut reply)
                    .context("Port is occupied by a non-ScanPilot application")?;
                if &reply != b"OK" {
                    bail!("Unexpected application on ScanPilot activation port");
                }
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        listener.set_nonblocking(true)?;
        if let Some(id) = document {
            enqueue_activation(id);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let worker = thread::spawn(move || {
            while !shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                        let mut bytes = Vec::new();
                        if (&mut stream).take(257).read_to_end(&mut bytes).is_err() {
                            continue;
                        }
                        let command = match std::str::from_utf8(&bytes) {
                            Ok("OPEN") => Some(String::new()),
                            Ok(request) => request
                                .strip_prefix("DOC:")
                                .filter(|id| valid_id(id))
                                .map(str::to_owned),
                            _ => None,
                        };
                        if let Some(command) = command {
                            enqueue_activation(command);
                            let _ = stream.write_all(b"OK");
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(100))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Some(Self {
            #[cfg(windows)]
            _mutex: None,
            stop,
            worker: Some(worker),
        }))
    }
}

#[cfg(windows)]
struct InstanceMutex(isize);
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        attributes: *const std::ffi::c_void,
        initial_owner: i32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}
#[cfg(windows)]
impl InstanceMutex {
    fn create() -> Result<Self> {
        let name: Vec<u16> = "Local\\ScanPilot.Desktop.Instance"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: name is NUL-terminated and lives through this call; null security
        // attributes request the current user's default security descriptor.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error())
                .context("Create ScanPilot single-instance mutex");
        }
        Ok(Self(handle as isize))
    }
}
#[cfg(windows)]
impl Drop for InstanceMutex {
    fn drop(&mut self) {
        // SAFETY: this RAII object owns exactly one live kernel handle.
        unsafe {
            CloseHandle(self.0 as *mut std::ffi::c_void);
        }
    }
}

static ACTIVATIONS: OnceLock<Mutex<std::collections::VecDeque<String>>> = OnceLock::new();

fn enqueue_activation(id: String) {
    if let Ok(mut queue) = ACTIVATIONS.get_or_init(Mutex::default).lock()
        && queue.len() < 32
    {
        queue.push_back(id);
    }
    wake_gui(true);
}

/// Poll from the UI update loop. Empty string means focus only; otherwise document ID.
pub fn take_activation() -> Option<String> {
    ACTIVATIONS
        .get_or_init(Mutex::default)
        .lock()
        .ok()?
        .pop_front()
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn activation_from_args() -> Option<String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    args.iter()
        .find_map(|arg| {
            arg.strip_prefix("scanpilot://document/")
                .map(|id| id.trim_end_matches('/'))
                .filter(|id| valid_id(id))
                .map(str::to_owned)
        })
        .or_else(|| {
            args.windows(2)
                .find(|pair| pair[0] == "--document")
                .map(|pair| pair[1].clone())
                .filter(|id| valid_id(id))
        })
        .or_else(|| {
            args.iter()
                .any(|arg| {
                    arg == "scanpilot://open" || arg == "scanpilot://open/" || arg == "--open"
                })
                .then(String::new)
        })
}

pub fn set_autostart(enabled: bool, exe: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use winreg::{RegKey, enums::*};
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
        if enabled {
            let exe = exe.canonicalize()?;
            key.set_value("ScanPilot", &format!("\"{}\" --minimized", exe.display()))?;
        } else if let Err(error) = key.delete_value("ScanPilot")
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, exe);
        bail!("Autostart requires Windows");
    }
}

pub fn open_file(path: &Path) -> Result<()> {
    if !path.is_file() {
        bail!("File does not exist: {}", path.display());
    }
    open_explorer(path)
}

pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        bail!("Folder does not exist: {}", path.display());
    }
    open_explorer(path)
}

fn open_explorer(path: &Path) -> Result<()> {
    let path = path.canonicalize()?;
    // Explorer handles the native extended-length prefix poorly.
    let text = path.to_string_lossy();
    let argument = text.strip_prefix(r"\\?\").unwrap_or(&text);
    Command::new(windows_program("explorer.exe"))
        .arg(argument)
        .spawn()?;
    Ok(())
}

fn windows_program(name: &str) -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join(name)
}

fn powershell_encoded(script: &str) -> String {
    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        result.push(BASE64[((bits >> 18) & 63) as usize] as char);
        result.push(BASE64[((bits >> 12) & 63) as usize] as char);
        result.push(if chunk.len() > 1 {
            BASE64[((bits >> 6) & 63) as usize] as char
        } else {
            '='
        });
        result.push(if chunk.len() > 2 {
            BASE64[(bits & 63) as usize] as char
        } else {
            '='
        });
    }
    result
}

/// Registers per-user portable identity/protocol. Moving the executable requires re-registration.
pub fn register_notifications(exe: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use winreg::{RegKey, enums::*};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (identity, _) =
            user.create_subkey(r"Software\Classes\AppUserModelId\ScanPilot.Desktop")?;
        identity.set_value("DisplayName", &"ScanPilot")?;
        identity.set_value("IconUri", &exe.to_string_lossy().as_ref())?;
        identity.set_value("ShowInSettings", &1u32)?;
        let (protocol, _) = user.create_subkey(r"Software\Classes\scanpilot")?;
        protocol.set_value("", &"URL:ScanPilot document")?;
        protocol.set_value("URL Protocol", &"")?;
        let (command, _) = protocol.create_subkey(r"shell\open\command")?;
        command.set_value("", &format!("\"{}\" \"%1\"", exe.display()))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        bail!("Notifications require Windows");
    }
}

const TOAST_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
[Windows.UI.Notifications.ToastNotifier, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
[Windows.UI.Notifications.ToastNotificationHistory, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] > $null
$title = [Security.SecurityElement]::Escape($env:SCANPILOT_TOAST_TITLE)
$body = [Security.SecurityElement]::Escape($env:SCANPILOT_TOAST_BODY)
$uri = 'scanpilot://open'
if ($env:SCANPILOT_TOAST_ID) { $uri = 'scanpilot://document/' + $env:SCANPILOT_TOAST_ID }
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml('<toast activationType="protocol" launch="' + $uri + '"><visual><binding template="ToastGeneric"><text>' + $title + '</text><text>' + $body + '</text></binding></visual><actions><action content="Review" activationType="protocol" arguments="' + $uri + '"/></actions></toast>')
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('ScanPilot.Desktop')
if ($env:SCANPILOT_TOAST_TEST -eq '1') {
    if ($null -ne $notifier.Setting -and $notifier.Setting.ToString() -ne 'Enabled') {
        throw ('Windows notifications are not enabled for ScanPilot: ' + $notifier.Setting + '. Enable ScanPilot notifications in Windows Settings > System > Notifications.')
    }
    $toast.Tag = 'ScanPilotSelfTest'
    $toast.Group = 'Diagnostics'
}
$notifier.Show($toast)
if ($env:SCANPILOT_TOAST_TEST -eq '1') {
    try {
        $found = $false
        for ($attempt = 0; $attempt -lt 20; $attempt++) {
            $history = [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory('ScanPilot.Desktop')
            foreach ($item in $history) {
                if ($item.Tag -eq 'ScanPilotSelfTest' -and $item.Group -eq 'Diagnostics' -and $item.Content.GetXml().Contains($env:SCANPILOT_TOAST_TITLE)) {
                    $found = $true
                    break
                }
            }
            if ($found) { break }
            Start-Sleep -Milliseconds 250
        }
        if (-not $found) {
            throw 'Windows accepted the toast but did not retain it in Notification Center. Check notification policy, Do not disturb, and whether notifications are disabled for this app.'
        }
        Write-Output 'ScanPilot WinRT delivery and Notification Center history verified.'
    } finally {
        [Windows.UI.Notifications.ToastNotificationManager]::History.Remove('ScanPilotSelfTest', 'Diagnostics', 'ScanPilot.Desktop')
    }
}
"#;

fn toast_command(title: &str, body: &str, id: &str, test: bool) -> Command {
    let mut command = Command::new(windows_program(
        r"System32\WindowsPowerShell\v1.0\powershell.exe",
    ));
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
        ])
        .arg(powershell_encoded(TOAST_SCRIPT))
        .env("SCANPILOT_TOAST_TITLE", title)
        .env("SCANPILOT_TOAST_BODY", body)
        .env("SCANPILOT_TOAST_ID", id)
        .env("SCANPILOT_TOAST_TEST", if test { "1" } else { "0" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

/// Synchronous CLI diagnostic. Call from the real built ScanPilot executable,
/// not a cargo-test executable, so registered protocol activation remains valid.
/// Sends one synthetic toast, checks Notification Center history, and removes only
/// the diagnostic tag/group. It never opens an inbox or changes any document.
pub fn test_notification(_app_dir: &Path) -> Result<()> {
    register_notifications(&std::env::current_exe()?)?;
    let output = toast_command(
        "ScanPilot notification self-test",
        "Synthetic diagnostic only. No documents were processed.",
        "",
        true,
    )
    .output()
    .context("Cannot start Windows PowerShell for the notification diagnostic")?;
    if !output.status.success() {
        bail!(
            "Windows notification self-test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    tracing::info!("{}", String::from_utf8_lossy(&output.stdout).trim());
    Ok(())
}

/// Genuine WinRT toast. Static PowerShell code reads data exclusively from environment
/// variables and XML-escapes it. Spawned on a worker; never waits on the GUI thread.
pub fn notify(_app_dir: &Path, document_id: &str, title: &str, body: &str) -> Result<()> {
    if !document_id.is_empty() && !valid_id(document_id) {
        bail!("Invalid document notification ID");
    }
    register_notifications(&std::env::current_exe()?)?;
    let title: String = title.chars().take(256).collect();
    let body: String = body.chars().take(2048).collect();
    let id = document_id.to_owned();
    thread::spawn(
        move || match toast_command(&title, &body, &id, false).output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => tracing::warn!(
                "Windows toast failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) => tracing::warn!("Cannot launch Windows toast helper: {error}"),
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activation_ids_cannot_inject_commands_or_xml() {
        assert!(valid_id("d33beab1-72df-4c79-a3f0-56a47ddf305b"));
        for bad in ["", "../file", "x&y", "x\"y", "x;y", "a b", "a\nb"] {
            assert!(!valid_id(bad));
        }
    }

    #[test]
    fn static_powershell_is_utf16le_base64() {
        assert_eq!(powershell_encoded(""), "");
        assert_eq!(powershell_encoded("A"), "QQA=");
        assert_eq!(powershell_encoded("AB"), "QQBCAA==");
        assert_eq!(powershell_encoded("ABC"), "QQBCAEMA");
    }

    #[test]
    fn localhost_ipc_routes_initial_document_later_document_and_focus() {
        use std::sync::atomic::AtomicUsize;
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        let guard = install_gui_activation(None, move || {
            // Reentrant registration access proves callbacks run outside the lock.
            drop(GUI_ACTIVATION.lock().unwrap());
            observed.fetch_add(1, Ordering::SeqCst);
        });
        let (sender, receiver) = std::sync::mpsc::channel();
        for command in [
            TrayCommand::Open,
            TrayCommand::Settings,
            TrayCommand::History,
            TrayCommand::Pause,
            TrayCommand::Refresh,
            TrayCommand::Exit,
        ] {
            dispatch_tray(&sender, command.clone());
            assert_eq!(receiver.recv().unwrap(), command);
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 6);
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let instance = SingleInstance::acquire_at_address(Some("first-document".into()), address)
            .unwrap()
            .unwrap();
        assert_eq!(take_activation().as_deref(), Some("first-document"));
        assert!(
            SingleInstance::acquire_at_address(Some("later-document".into()), address)
                .unwrap()
                .is_none()
        );
        assert_eq!(take_activation().as_deref(), Some("later-document"));
        assert!(
            SingleInstance::acquire_at_address(None, address)
                .unwrap()
                .is_none()
        );
        assert_eq!(take_activation().as_deref(), Some(""));
        drop(instance);
        assert_eq!(wakes.load(Ordering::SeqCst), 9);
        let replacement = install_gui_activation(None, || {});
        drop(guard);
        assert!(GUI_ACTIVATION.lock().unwrap().is_some());
        drop(replacement);
        assert!(GUI_ACTIVATION.lock().unwrap().is_none());
    }
}
