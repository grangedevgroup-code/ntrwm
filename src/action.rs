//! Everything the desktop can be asked to do, whether from a menu, a key or a button.

use std::path::PathBuf;

use crate::ui::theme::ThemeKind;

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapArea {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    Restore,
    Minimize,
    Maximize,
    ToggleMaximize,
    Snap(SnapArea),
    ToggleOnTop,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerCommand {
    ShutDown,
    Restart,
    Sleep,
    LogOut,
    Lock,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    LaunchApp(String),
    OpenPath(PathBuf),
    RunCommand(String),
    OpenTerminal,
    OpenFiles,
    OpenWeb,
    OpenStartMenu,
    ShowRunDialog,
    ShowSettings,
    ShowShutDownDialog,
    ShowAbout,
    ShowDesktop,
    CascadeWindows,
    TileWindows,
    Window(WindowId, WindowCommand),
    FocusedWindow(WindowCommand),
    SnapFocused(Direction),
    WindowMenu,
    ActivateTaskButton(usize),
    Power(PowerCommand),
    SetTheme(ThemeKind),
    ChangeVolume(i32),
    SetVolume(i32),
    ToggleMute,
    ToggleMicrophone,
    ChangeBrightness(i32),
    Media(&'static str),
    Screenshot,
    ConnectWifi { name: String, is_secured: bool, is_known: bool },
    SetWifi(bool),
    OpenNetworkEditor,
    TrayMenuItem { service: String, menu: String, id: i32 },
    ChooseOption { control: usize, option: usize },
    RefreshDesktop,
    SwitchTerminal(i32),
    NextKeyboardLayout,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}
