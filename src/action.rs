//! Everything the desktop can be asked to do, whether from a menu, a key or a button.

use std::path::PathBuf;

use crate::{
    clock::Day,
    services::SoundSide,
    ui::desktop::Step as IconStep,
    ui::taskbar::TaskbarSide,
    ui::theme::{Look, ThemeKind},
};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCommand {
    Cut,
    Copy,
    CopyPath,
    Delete,
    Rename,
    Properties,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NewItem {
    Folder,
    TextDocument,
    /// A file of one of the built-in types, by its extension.
    File(&'static str),
    Shortcut,
    /// A copy of a file from the Templates folder.
    FromTemplate(PathBuf),
}

/// The pages of the panel above the tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Tiles for the settings people change most.
    Quick,
    Calendar,
    Network,
    Bluetooth,
    Sound,
    Display,
    Power,
    Clipboard,
    Notifications,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinPlace {
    Start,
    Taskbar,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    File(FileCommand, Vec<PathBuf>),
    New(NewItem),
    OpenSelectedIcons,
    SelectAllIcons,
    ClearIconSelection,
    /// Moves the keyboard between desktop icons, adding to the selection when extends is set.
    StepIcons {
        step: IconStep,
        extends: bool,
    },
    /// Selects the next desktop icon whose name starts with a letter.
    JumpToIcon(char),
    /// Opens the menu of the selected desktop icons where the keyboard is.
    OpenIconMenu,
    PasteFiles,
    EmptyTrash,
    OpenTerminalIn(PathBuf),
    OpenWith {
        app: String,
        path: PathBuf,
    },
    SortDesktop(&'static str),
    SetIconSize(i32),
    ToggleDesktopIcons,
    ToggleSystemMonitor,
    /// Reads the settings file again.
    ReloadConfig,
    SetPinned {
        place: PinPlace,
        app: String,
        is_pinned: bool,
    },
    ToggleAllApps,
    OpenPage(Page),
    SetLook(Look),
    SetTaskbarSide(TaskbarSide),
    SetMicrophone(i32),
    ChangeMicrophone(i32),
    SetBrightness(i32),
    SetSoundDevice(SoundSide, String),
    SetBluetooth(bool),
    SearchBluetooth(bool),
    ConnectBluetooth(String),
    DisconnectBluetooth(String),
    ForgetBluetooth(String),
    SetPowerMode(String),
    KeepAwake(bool),
    SetQuiet(bool),
    SetNightLight(bool),
    SetNightLightStrength(i32),
    SetNightSchedule(bool),
    SelectDay(Day),
    /// Shows a later or earlier month in the calendar.
    TurnMonth(i32),
    AddEvent(Day),
    EditEvent(u64),
    ClearNotifications,
    CopyText(String),
    ClearClipboard,
    SetScale {
        screen: String,
        percent: i32,
    },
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
    ToggleTaskView,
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
    ConnectWifi {
        name: String,
        is_secured: bool,
        is_known: bool,
    },
    SetWifi(bool),
    OpenNetworkEditor,
    TrayMenuItem {
        service: String,
        menu: String,
        id: i32,
    },
    ChooseOption {
        control: usize,
        option: usize,
    },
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
