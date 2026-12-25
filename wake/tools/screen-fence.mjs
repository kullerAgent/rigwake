// The fence: reads a built program (the helper, a test program, the layout probe or the system
// proof) and runs nothing. screen.ps1 runs MinGW's objdump -p on the program and hands its
// listing (on standard input) and the program's path to this file.
// The program is read two ways, and the two must agree:
//   1. objdump's listing: every DLL the program imports, and every function by name;
//   2. a plain search of the file's bytes for each name, as ASCII and as UTF-16, which also
//      finds a name kept as text for a look-up at run time, whatever text touches it.
// Then it is judged against four lists, and the system proof against its own (PROOF_ONLY,
// SYSTEM_NEVER, PROOF_NO_WINDOW). It fails closed: no listing, an unreadable or cut one, fewer
// than 10 DLLs (or, for the probe and the system proof, a DLL off its short list), the known
// import missing, or the readers disagreeing is each a failure.
// The helper's source is scanned as text too, for every other way to name or reach such a call,
// and so is the system proof's folder, proofs/system-proof, with its Cargo.toml.
// Design: docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md, "Two fences: the
// compiler, then the built file", and "Proof 5a: the fence" under "Proofs: as found"; for the
// system proof, docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "The
// fence" and "Proofs first", and its plan's Part A.
//
//   node wake/tools/screen-fence.mjs program --role dev|installed|test|probe|proof [--real-sink] --file <program>
//        judges one program; objdump -p's listing of it comes on standard input. Only the
//        installed program may have --real-sink
//   node wake/tools/screen-fence.mjs source <crate folder>
//        scans wake/screen's source, Cargo.toml, proofs and layout probe as text, and the
//        cargo settings in it and every folder above it
//
// Exit 0: passed. Exit 1: failed, each reason on a line of its own. It only reads.
import { existsSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// ---- The four lists ---------------------------------------------------------------------------

/** Calls that act on the desktop, hook input or reach other programs: absent from every build. */
export const NEVER_FUNCTIONS = [
  'keybd_event', 'mouse_event', 'SetCursorPos', 'SetPhysicalCursorPos', 'BlockInput', 'InjectTouchInput',
  'InitializeTouchInjection', 'InjectSyntheticPointerInput', 'CreateSyntheticPointerDevice', 'SetWindowsHookExW',
  'SetWindowsHookExA', 'AttachThreadInput', 'SetKeyboardState', 'ClipCursor',
  // The message calls that reach other programs.
  'SendMessageW', 'SendMessageA', 'SendMessageTimeoutW', 'SendNotifyMessageW', 'PostThreadMessageW', 'SendDlgItemMessageW',
];

/**
 * The calls of the windows library's part for desktops (Win32_System_StationsAndDesktops) that act
 * on a desktop or a window station. Added to NEVER_ADDED at proof 4's review. The part's reads stay
 * allowed, pinned to the target check's file (TARGET_READS below). SetThreadDesktop left this list at
 * full access, build step 3, Part A, as the design's "The fence" says: it is the installed build's
 * own, pinned to one file (INSTALLED_ONLY). The rest of the group stays never, for every program.
 */
export const DESKTOP_ACTS = [
  'SwitchDesktop', 'CreateDesktopA', 'CreateDesktopW', 'CreateDesktopExA', 'CreateDesktopExW',
  'CreateWindowStationA', 'CreateWindowStationW', 'SetProcessWindowStation', 'SetUserObjectInformationA',
  'SetUserObjectInformationW',
];

/**
 * The calls of the windows library's part for time (Win32_System_Time) that act: they change the
 * PC's time zone. Added to NEVER_ADDED at the review of stage 2's build step 2, which switched the
 * part on in every build for the tray's local time. The part's reads stay allowed.
 */
export const TIME_ACTS = ['SetTimeZoneInformation', 'SetDynamicTimeZoneInformation'];

/**
 * The calls of the windows library's part for the keyboard and mouse
 * (Win32_UI_Input_KeyboardAndMouse) that act and that the helper never uses: they change the
 * owner's own mouse and keyboard settings. Added to NEVER_ADDED at the review of stage 2's build
 * step 5, which switched the part on in the installed build. The helper sends input and registers
 * its stop key (REAL_ONLY below); it reads the settings and never changes them.
 */
export const INPUT_ACTS = [
  'SwapMouseButton', 'SetDoubleClickTime', 'ActivateKeyboardLayout', 'LoadKeyboardLayoutA', 'LoadKeyboardLayoutW',
  'UnloadKeyboardLayout',
];

/**
 * The calls of the windows library's part for shutting down (Win32_System_Shutdown) that the
 * helper never uses: they sign the owner out, shut the PC down or restart it. Added to NEVER_ADDED
 * at the review of stage 2's build step 5. The helper's one call of the part locks the PC
 * (REAL_ONLY below). It never restarts or shuts down the PC. It sleeps and wakes it only by the
 * timer the owner set.
 */
export const SHUTDOWN_ACTS = [
  'ExitWindowsEx', 'InitiateShutdownA', 'InitiateShutdownW', 'InitiateSystemShutdownA', 'InitiateSystemShutdownW',
  'InitiateSystemShutdownExA', 'InitiateSystemShutdownExW',
];

/**
 * The windows library's other call that puts the PC to sleep (Win32_System_Power, on in every build
 * since stage 1). The Timer has one sleep call, in one file (REAL_ONLY and POWER_FILE below), so
 * this one is never used. Design: docs/superpowers/specs/2026-12-23-rigwake-timer-design.md, rule 12.
 */
export const POWER_ACTS = ['SetSystemPowerState'];

/**
 * Not in the design's list; added with the fence (proof 5a) because each does what a name on that
 * list does: the A twins of its message calls and of the one kept call, two more message calls that
 * reach other programs, the older hook calls and the event hook ("no hook of any kind"), and the
 * two user32 calls that Windows' other injection interface is built on. Proof 4's review added the
 * desktop part's calls that act (DESKTOP_ACTS).
 */
export const NEVER_ADDED = [
  'PostMessageA', 'SendMessageTimeoutA', 'SendNotifyMessageA', 'PostThreadMessageA', 'SendDlgItemMessageA',
  'SendMessageCallbackW', 'SendMessageCallbackA', 'BroadcastSystemMessage', 'BroadcastSystemMessageA',
  'BroadcastSystemMessageW', 'BroadcastSystemMessageExA', 'BroadcastSystemMessageExW',
  'SetWindowsHookA', 'SetWindowsHookW', 'SetWinEventHook', 'InjectMouseInput', 'InjectKeyboardInput',
  // Added at the review, from user32's own list of exports: its other injection calls, one more
  // hook call, and the IME message calls, which reach another program's input.
  'InjectPointerInput', 'InjectDeviceInput', 'InjectGenericHidInput', 'InjectTouchpadAction',
  'InitializePointerDeviceInjection', 'InitializePointerDeviceInjectionEx', 'InitializeGenericHidInjection',
  'InitializeInputDeviceInjection', 'SetWindowsHookExAW', 'RegisterUserApiHook', 'SendIMEMessageExA', 'SendIMEMessageExW',
  // Added at proof 4's review, from the windows library's part for desktops, which proof 4 switched
  // on in every build to read the input desktop's name. The part's calls that act: they change
  // which desktop takes the owner's input, move the program to another window station, make a
  // desktop or a window station, or change a desktop's settings.
  ...DESKTOP_ACTS,
  // Added at the review of stage 2's build step 2, from the windows library's part for time: the
  // calls that change the PC's time zone.
  ...TIME_ACTS,
  // Added at the review of stage 2's build step 5, from the two parts the installed build switches
  // on with inject: the calls that change the owner's mouse and keyboard settings, and the calls
  // that sign the owner out, shut the PC down or restart it.
  ...INPUT_ACTS,
  ...SHUTDOWN_ACTS,
  // Added with the Timer: the other call that puts the PC to sleep.
  ...POWER_ACTS,
];

/**
 * An imported name that starts like Windows' injection and hook calls fails too, on a list or not,
 * so the next such call Windows adds is caught as well. Added at the review.
 */
export const NEVER_IMPORT_PATTERN = /^(?:Inject|Initialize\w*Injection|SetWindowsHook)/;

/**
 * Longer Windows names that hold a list name inside them. A hit inside one of these is that other
 * name and is passed over: GetClipCursor only reads, and OpenProcessToken (the system proof's read
 * of its own token) is not OpenProcess. Any other hit fails, whatever text is round it.
 */
export const LONGER_NAMES = {
  ClipCursor: ['GetClipCursor'], OpenProcess: ['OpenProcessToken'],
  // Added at the review of Proof S: CreateProcessA (PROOF_NEVER) is inside the proof's one start call.
  CreateProcessA: ['CreateProcessAsUserW'],
  // Added at full access, build step 2, Part J: the windows library's COM methods
  // ID3D11Fence::SetEventOnCompletion, IDXGIDevice2::EnqueueSetEvent and IAudioEndpoint::SetEventHandle
  // hold SetEvent (INSTALLED_SHARED) in their names, which the development and test programs keep
  // in their symbol names.
  SetEvent: ['SetEventOnCompletion', 'EnqueueSetEvent', 'SetEventHandle'],
  // The unlock plan, part H6: a test command inside another. Only the look for what the development
  // program must hold reads it; the installed program fails on `lock on` wherever it stands.
  'lock on': ['endlock on'],
};

/**
 * Texts that reach input another way, looked for in any case. InputInjector is the design's;
 * the three others (added at the review) start a script that sends keys to other programs.
 * SendKeys alone is not one: today's programs hold dtls error names such as SendKeysNotAvailable.
 */
export const NEVER_TEXTS = ['InputInjector', 'WScript.Shell', 'SendWait', 'powershell'];
const NEVER_TEXT_WHY = {
  InputInjector: "Windows' other way to inject input",
  'WScript.Shell': 'the script host, which sends keys to other programs',
  SendWait: ".NET's call that sends keys to other programs",
  powershell: 'a shell, which can send keys to other programs',
};

/** No build imports from these, or names them. Looked for in any case. */
export const NEVER_DLLS = ['win32u.dll', 'UIAutomationCore.dll', 'oleacc.dll'];

/** A DLL's name without ".dll", in lower case: link! names a DLL as written, and LoadLibrary adds ".dll". */
const stem = (name) => name.toLowerCase().replace(/\.dll$/, '');
/** The never DLLs as they are matched: with ".dll" or without, in any case. */
export const NEVER_DLL_STEMS = NEVER_DLLS.map(stem);

/**
 * UI Automation's class ids. Through COM it drives other programs' controls, and COM loads its DLL
 * by the class id, so the program imports nothing from it. Looked for as the GUID's 16 bytes and as
 * text in any case. Added at the review.
 */
export const NEVER_CLSIDS = {
  CUIAutomation: 'ff48dba4-60ef-4201-aa87-54103eef594e',
  CUIAutomation8: 'e22ad333-b25f-460c-83d0-0581107395c9',
};

/**
 * The real sink's calls: absent until build step 5, then all present in the installed build. The
 * Timer's sleep call is one of them: no build Claude runs holds it, so none can put the PC to sleep.
 */
export const REAL_ONLY = ['SendInput', 'LockWorkStation', 'RegisterHotKey', 'SetSuspendState'];

/** The one message call the helper keeps, for its own tray window: present in both helpers. */
export const OWN_WINDOW_ONLY = ['PostMessageW'];

/**
 * The system proof's own calls, which it must import: the service calls, the start of a program
 * as the system in the owner's session, the token calls for it, the move to the secure desktop,
 * the stop keys, and (from Part B, as the built proof holds them) the read of the session at the
 * PC's screen. The development, test and probe programs hold none of them. The installed one holds
 * RegisterHotKey, whose real sink rule stays (REAL_ONLY), and those of INSTALLED_ONLY.
 * Design: docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md, "The fence";
 * plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "Part A".
 */
export const PROOF_ONLY = [
  'StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus', 'CreateProcessAsUserW', 'DuplicateTokenEx',
  'SetTokenInformation', 'OpenDesktopW', 'SetThreadDesktop', 'RegisterHotKey', 'WTSGetActiveConsoleSessionId',
];

/**
 * The switch of a token's rights. It left PROOF_ONLY at the review of Proof S: Microsoft's page
 * for CreateProcessAsUserW says the call switches on the rights it needs for its own length. So no
 * program holds it, the proof included, and the source scan refuses it everywhere.
 */
export const TOKEN_RIGHTS_NEVER = ['AdjustTokenPrivileges'];

/**
 * Added at the review of Proof S: what the system proof must not hold, from kernel32 or anywhere.
 * It starts no program but by CreateProcessAsUserW (in PROOF_ONLY), makes no pipe, and opens,
 * ends or lists no other program or thread.
 */
export const PROOF_NEVER = [
  'CreateProcessW', 'CreateProcessA', 'WinExec', 'CreateNamedPipeW', 'OpenThread', 'TerminateProcess', 'Process32FirstW', 'Process32NextW',
];

/**
 * The design's new never names: the calls a remote-access tool of the bad kind uses and this one
 * does not. Judged for the system proof first; from step 2's Part A for every kind of program, and
 * in every file the source scan reads.
 */
export const SYSTEM_NEVER = [
  // Writing into another program's memory or starting a thread there.
  'WriteProcessMemory', 'VirtualAllocEx', 'CreateRemoteThread',
  // Signing in as someone, and acting under another program's token.
  'LogonUserW', 'ImpersonateLoggedOnUser', 'ImpersonateNamedPipeClient', 'OpenThreadToken', 'SetThreadToken',
  // Starting a program by other ways than CreateProcessAsUserW.
  'CreateProcessWithTokenW', 'CreateProcessWithLogonW',
  // Reaching into another program.
  'ReadProcessMemory', 'QueueUserAPC', 'SetThreadContext',
  // Changing who may touch an object or a file.
  'SetSecurityInfo', 'SetNamedSecurityInfoW', 'SetUserObjectSecurity',
  // The window station calls.
  'OpenWindowStationW',
  // Making or changing a service from inside the program.
  'CreateServiceW', 'ChangeServiceConfigW', 'DeleteService',
  // The Ctrl+Alt+Del call, and ending or disconnecting a session.
  'SendSAS', 'WTSLogoffSession', 'WTSDisconnectSession',
];

/** The system proof has no window and posts no message: none of these is in it. */
export const PROOF_NO_WINDOW = ['CreateWindowExW', 'CreateWindowExA', 'RegisterClassExW', 'PostMessageW'];

/**
 * The system proof opens no other program: it reads only its own token (OpenProcessToken on its
 * own process) and the input desktop's name, so the open of another program's process is not in
 * it. Added at Part B, when the proof stopped using the target check's read of the front window.
 */
export const PROOF_NO_OTHER = ['OpenProcess'];

/**
 * Part H: the core's stop thread has no window, as the core has none. Its file makes no window,
 * keeps no window procedure, posts no message and reads no message but its own thread's, and each
 * of its registrations names no window. Orders reach it by a channel and an event.
 * Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-step2-system.md, "Part H", reading 12.
 */
export const HOTKEY_FILE = 'src/local/hotkey.rs';
export const HOTKEY_NO_WINDOW = [
  'CreateWindowExW', 'CreateWindowExA', 'RegisterClassExW', 'RegisterClassW', 'HWND_MESSAGE', 'DefWindowProcW',
  'PostMessageW', 'SendMessageW', 'GetMessageW', 'DispatchMessageW', 'HWND',
];

/**
 * Full access, build step 3, Part A: the desktop file, the only one under src/ that may move a
 * thread to another desktop (OpenDesktopW and SetThreadDesktop, in INSTALLED_ONLY) or name a
 * desktop's access word beyond the read-only one.
 * Plan: docs/superpowers/plans/2026-12-20-rigwake-screen-full-access-step3-secure-desktop.md, "Part A".
 */
export const DESK_FILE = 'src/local/desk.rs';

/**
 * Full access, build step 2, Part A: the calls only the installed build may hold, each pinned to
 * one file under local/ and known by the DLL that the windows library (0.101.0) links it from.
 * The role installed must hold them (from Part J), every other kind may not (the system proof keeps
 * its own, PROOF_ONLY), and in the source each is named only in its one file. Step 3's Part A added
 * the desktop moves: Part D brought SetThreadDesktop into the program, and Part F OpenDesktopW.
 * Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-step2-system.md, "Part A" and "Part J".
 */
const pinned = (file, dll, ...names) => names.map((name) => [name, { file, dll }]);
export const INSTALLED_ONLY = Object.fromEntries([
  // The service: it hands itself to Windows, takes Windows' stop and the session changes, and says how it is.
  ...pinned('src/local/service.rs', 'advapi32.dll', 'StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus'),
  // The service's own token copied and its session set; the user's token at the PC's screen, and which session that is.
  ...pinned('src/local/token.rs', 'advapi32.dll', 'DuplicateTokenEx', 'SetTokenInformation'),
  ...pinned('src/local/token.rs', 'wtsapi32.dll', 'WTSQueryUserToken'),
  // Part H: a token's account read as text, for the pure checks of who runs and who is signed in.
  ...pinned('src/local/token.rs', 'advapi32.dll', 'ConvertSidToStringSidW'),
  ...pinned('src/local/token.rs', 'kernel32.dll', 'WTSGetActiveConsoleSessionId'),
  // The real start: a program with a given token, an environment made for it, and the list of what it gets.
  ...pinned('src/local/startas.rs', 'advapi32.dll', 'CreateProcessAsUserW'),
  ...pinned('src/local/startas.rs', 'userenv.dll', 'CreateEnvironmentBlock', 'DestroyEnvironmentBlock'),
  ...pinned('src/local/startas.rs', 'kernel32.dll', 'InitializeProcThreadAttributeList', 'UpdateProcThreadAttribute', 'DeleteProcThreadAttributeList'),
  // The job each core runs in, which ends with its handle.
  ...pinned('src/local/job.rs', 'kernel32.dll', 'CreateJobObjectW', 'SetInformationJobObject'),
  // A folder's owner and list, read from its kept handle, and the list as text.
  ...pinned('src/local/folder.rs', 'advapi32.dll', 'GetSecurityInfo', 'ConvertSecurityDescriptorToStringSecurityDescriptorW'),
  // The wake event opened by its name, and its list made from text.
  ...pinned('src/local/wake.rs', 'kernel32.dll', 'OpenEventW'),
  ...pinned('src/local/wake.rs', 'advapi32.dll', 'ConvertStringSecurityDescriptorToSecurityDescriptorW'),
  // Libraries from System32 only, and the extension points off.
  ...pinned('src/local/harden.rs', 'kernel32.dll', 'SetProcessMitigationPolicy', 'SetDefaultDllDirectories'),
  // Part J: the ask window reads the windows above it (whether each is visible, and its place on
  // the screen), and does nothing else with them. Its walk up the order, GetWindow, starts too many
  // other names the programs keep as text to be looked for in the bytes, so it is on no list.
  ...pinned('src/local/askwin.rs', 'user32.dll', 'GetWindowRect', 'IsWindowVisible'),
  // Step 2's security review: a visible window above that the compositor cloaks draws nothing, so
  // the ask window reads each one's cloak word too.
  ...pinned('src/local/askwin.rs', 'dwmapi.dll', 'DwmGetWindowAttribute'),
  // Step 3's Part A: the secure desktop opened by its name, and a thread of the core's own moved to
  // another desktop.
  ...pinned(DESK_FILE, 'user32.dll', 'OpenDesktopW', 'SetThreadDesktop'),
]);
export const INSTALLED_ONLY_NAMES = Object.keys(INSTALLED_ONLY);

/**
 * Part J: the installed build's names that two of its files share, so no one file holds them.
 * SetEvent sets an event: the wake sets the core's wake event (the plan's reading 2), and the
 * core's stop thread is woken by its own event (reading 12). The installed program must hold it,
 * no other kind may, and in the source it is named only in those two files.
 */
export const INSTALLED_SHARED = {
  SetEvent: { files: ['src/local/wake.rs', 'src/local/hotkey.rs'], dll: 'kernel32.dll' },
};
export const INSTALLED_SHARED_NAMES = Object.keys(INSTALLED_SHARED);
/** Every name the installed program must hold, Part J's "must hold", and that no other kind may. */
export const INSTALLED_MUST = [...INSTALLED_ONLY_NAMES, ...INSTALLED_SHARED_NAMES];
const installedDll = (name) => (INSTALLED_ONLY[name] ?? INSTALLED_SHARED[name]).dll;

/**
 * Step 2's security review, finding 6: the installed program's other names, which the development
 * program does not hold, each with its files and the DLL the windows library (0.101.0) links it
 * from. They are judged with both programs together (judgeBoth): any name the installed program
 * imports and the development program does not must be on a list (INSTALLED_MUST, REAL_ONLY, this
 * table or INSTALLED_UNCLEAR), or the fence fails. In the source each is named only in its files
 * (the system proof's win.rs keeps its own UnregisterHotKey and PeekMessageW, PROOF_KEEPS). They
 * are not looked for in the bytes: many start longer names the programs keep (GetWindow,
 * GetWindowRect, GetWindowLongPtrW and more). Part J's note listed them.
 */
const extra = (files, dll, ...names) => names.map((name) => [name, { files, dll }]);
const ASK_AND_QR = ['src/local/askwin.rs', 'src/local/qrwin.rs'];
export const INSTALLED_EXTRA = Object.fromEntries([
  // The ask window and the pairing code's window: placed by the screen's scale, kept out of
  // captures, shown, and painted with the system's colours and a font of their own.
  ...extra(ASK_AND_QR, 'user32.dll', 'AdjustWindowRectExForDpi', 'BeginPaint', 'EndPaint', 'DrawTextW', 'GetDpiForWindow', 'GetSysColor',
    'InvalidateRect', 'LoadCursorW', 'SetWindowDisplayAffinity', 'SetWindowPos', 'ShowWindow'),
  ...extra(ASK_AND_QR, 'gdi32.dll', 'CreateFontIndirectW', 'DeleteObject', 'SelectObject', 'SetBkMode', 'SetTextColor'),
  // The ask window alone: its buttons drawn, and its walk up the windows above it (the cover read).
  ...extra(['src/local/askwin.rs'], 'user32.dll', 'DrawFrameControl', 'GetWindow'),
  // The pairing code's window alone: the code's picture.
  ...extra(['src/local/qrwin.rs'], 'gdi32.dll', 'SetDIBitsToDevice'),
  // The core's stop thread: its stop keys let go, and its own thread's messages and its event waited on.
  ...extra(['src/local/hotkey.rs'], 'user32.dll', 'UnregisterHotKey', 'PeekMessageW', 'MsgWaitForMultipleObjects'),
  // The real sink: the keyboard's layout and keys, the pointer's place, the screen and window under
  // it, and the thread's scale, each only read.
  ...extra(['src/input/inject.rs'], 'user32.dll', 'GetAncestor', 'GetAsyncKeyState', 'GetAwarenessFromDpiAwarenessContext', 'GetCursorPos',
    'GetDoubleClickTime', 'GetKeyboardLayout', 'GetMonitorInfoW', 'GetThreadDpiAwarenessContext', 'MapVirtualKeyExW', 'MonitorFromPoint',
    'VkKeyScanExW', 'WindowFromPoint'),
  // The installed places: Windows' own folders, asked of Windows by their known ids.
  ...extra(['src/local/place.rs'], 'shell32.dll', 'SHGetKnownFolderPath'),
]);
export const INSTALLED_EXTRA_NAMES = Object.keys(INSTALLED_EXTRA);
/**
 * The installed program's names whose part is not clear yet, each with a comment saying what is
 * known (name to { why }). None today. A name goes here, never off every list: judgeBoth fails on a
 * name on no list.
 */
export const INSTALLED_UNCLEAR = {};
/** The system proof's own copies of two table names, in its win.rs: its stop keys let go, and its messages read. */
const PROOF_KEEPS = ['UnregisterHotKey', 'PeekMessageW'];
/** The line that parts the two listings in the input of the command line's both. */
export const BOTH_SEPARATOR = '#### rigwake-fence: the installed program ####';

/**
 * Judges the development and the installed program together, from their objdump -p listings
 * (finding 6). Every name the installed program imports and the development program does not is on
 * a list; each INSTALLED_EXTRA name is the installed program's alone, from its own DLL. Returns
 * { pass, reasons, own }: `own` counts the installed program's names the development one lacks.
 */
export function judgeBoth({ devListing, installedListing } = {}) {
  const reasons = [];
  const dev = readListing(devListing);
  const installed = readListing(installedListing);
  for (const problem of dev.problems) reasons.push(`the development program: ${problem}`);
  for (const problem of installed.problems) reasons.push(`the installed program: ${problem}`);
  const known = new Set([...INSTALLED_MUST, ...REAL_ONLY, ...INSTALLED_EXTRA_NAMES, ...Object.keys(INSTALLED_UNCLEAR)]);
  const own = [...installed.imports.keys()].filter((name) => !dev.imports.has(name));
  for (const name of own.filter((n) => !known.has(n))) {
    reasons.push(`the installed program imports ${name} (from ${[...installed.imports.get(name)].join(', ')}), which the development program does not, and it is on no list: put it on INSTALLED_EXTRA with its files, or on INSTALLED_UNCLEAR with why`);
  }
  for (const [name, { dll }] of Object.entries(INSTALLED_EXTRA)) {
    if (!installed.imports.has(name)) reasons.push(`INSTALLED_EXTRA lists ${name}, but the installed program does not import it: take it off`);
    if (dev.imports.has(name)) reasons.push(`the development program imports ${name} too, so it is not the installed build's own: take it off INSTALLED_EXTRA`);
    for (const from of installed.imports.get(name) ?? []) {
      if (from !== dll) reasons.push(`the installed program imports ${name} from ${from}: the table names Windows' own, from ${dll}`);
    }
  }
  return { pass: reasons.length === 0, reasons, own: own.length };
}

/**
 * The coordinator's word on Part A's stop (2026-12-19), as Stop 3 for ntdll: Rust's standard
 * library imports these three from kernel32 for its own Command, so the development program and
 * the test programs hold them today. They may be there, as the standard library's own, by exact
 * name. Alone they only build a list for a start; a start as another user still needs
 * CreateProcessAsUserW and CreateEnvironmentBlock, refused outside the installed build. The source
 * scan still pins them as text to the real starter, src/local/startas.rs.
 */
export const STD_START_NAMES = ['InitializeProcThreadAttributeList', 'UpdateProcThreadAttribute', 'DeleteProcThreadAttributeList'];

/** The real starter (Part I), the only file that may start a program as another user. */
export const REAL_STARTER_FILE = 'src/local/startas.rs';
/** The token file, the only one that may name a token's linked token or an access word beyond the two read-only ones. */
export const TOKEN_FILE = 'src/local/token.rs';
/** The wake event's file, the only one that may hold the event's name. */
export const WAKE_FILE = 'src/local/wake.rs';
/** The wake event's name, without its `Local\` (the plan's reading 2). */
export const WAKE_EVENT = 'RigWakeScreenWake';
/** A token's linked token: the administrator half the ask runs with (Part J). */
const TOKEN_LINKED = 'TokenLinkedToken';

/**
 * Stop 3 of the plan: the seven names Rust's own standard library imports from ntdll, read from
 * the installed build as last built. They may be in the development and the installed program;
 * any other name from ntdll fails them. The system proof keeps its own two (PROOF_NAMES).
 */
export const NTDLL_NAMES = ['NtCreateFile', 'NtCreateNamedPipeFile', 'NtOpenFile', 'NtReadFile', 'NtSetInformationFile', 'NtWriteFile', 'RtlNtStatusToDosError'];

/** The two read-only access words, for a token and for a process: they may be in any file. */
export const ACCESS_READS = ['TOKEN_QUERY', 'PROCESS_QUERY_LIMITED_INFORMATION'];
/**
 * Every other access word of a token or a process, as the windows library (0.101.0) has them
 * (TOKEN_ACCESS_MASK and PROCESS_ACCESS_RIGHTS): only the token file may name one. A mask made
 * from a number is refused outside that file too.
 */
export const ACCESS_WORDS = [
  'TOKEN_ACCESS_PSEUDO_HANDLE', 'TOKEN_ACCESS_PSEUDO_HANDLE_WIN8', 'TOKEN_ACCESS_SYSTEM_SECURITY', 'TOKEN_ADJUST_DEFAULT', 'TOKEN_ADJUST_GROUPS',
  'TOKEN_ADJUST_PRIVILEGES', 'TOKEN_ADJUST_SESSIONID', 'TOKEN_ALL_ACCESS', 'TOKEN_ASSIGN_PRIMARY', 'TOKEN_DELETE', 'TOKEN_DUPLICATE', 'TOKEN_EXECUTE',
  'TOKEN_IMPERSONATE', 'TOKEN_QUERY_SOURCE', 'TOKEN_READ', 'TOKEN_READ_CONTROL', 'TOKEN_TRUST_CONSTRAINT_MASK', 'TOKEN_WRITE', 'TOKEN_WRITE_DAC',
  'TOKEN_WRITE_OWNER',
  'PROCESS_ALL_ACCESS', 'PROCESS_CREATE_PROCESS', 'PROCESS_CREATE_THREAD', 'PROCESS_DELETE', 'PROCESS_DUP_HANDLE', 'PROCESS_QUERY_INFORMATION',
  'PROCESS_READ_CONTROL', 'PROCESS_SET_INFORMATION', 'PROCESS_SET_LIMITED_INFORMATION', 'PROCESS_SET_QUOTA', 'PROCESS_SET_SESSIONID',
  'PROCESS_STANDARD_RIGHTS_REQUIRED', 'PROCESS_SUSPEND_RESUME', 'PROCESS_SYNCHRONIZE', 'PROCESS_TERMINATE', 'PROCESS_VM_OPERATION', 'PROCESS_VM_READ',
  'PROCESS_VM_WRITE', 'PROCESS_WRITE_DAC', 'PROCESS_WRITE_OWNER',
];
/** An access mask made from a number. */
const ACCESS_MASK_MADE = /\b(?:TOKEN_ACCESS_MASK|PROCESS_ACCESS_RIGHTS)\s*\(/g;

/** Step 3's Part A: a desktop's read-only access word, which may be in any file. No right at all, DESKTOP_ACCESS_FLAGS(0), may too. */
export const DESK_ACCESS_READS = ['DESKTOP_READOBJECTS'];
/**
 * Every other access word a desktop can be opened with, as the windows library (0.101.0) has them:
 * the rest of DESKTOP_ACCESS_FLAGS, and the general words, since OpenDesktopW takes a plain number.
 * Under src/ only the desktop file (DESK_FILE) may name one, or make a desktop's mask from a number
 * other than 0.
 */
export const DESK_ACCESS_WORDS = [
  'DESKTOP_CREATEMENU', 'DESKTOP_CREATEWINDOW', 'DESKTOP_DELETE', 'DESKTOP_ENUMERATE', 'DESKTOP_HOOKCONTROL', 'DESKTOP_JOURNALPLAYBACK',
  'DESKTOP_JOURNALRECORD', 'DESKTOP_READ_CONTROL', 'DESKTOP_SWITCHDESKTOP', 'DESKTOP_SYNCHRONIZE', 'DESKTOP_WRITEOBJECTS', 'DESKTOP_WRITE_DAC',
  'DESKTOP_WRITE_OWNER',
  'GENERIC_ALL', 'GENERIC_EXECUTE', 'GENERIC_READ', 'GENERIC_WRITE', 'MAXIMUM_ALLOWED',
];
/** A desktop's access mask made from a number other than 0. */
const DESK_MASK_MADE = /\bDESKTOP_ACCESS_FLAGS\s*\((?!\s*0\s*\))/g;

/**
 * The files that may name the starter's `open_folder`: the starter and the face (step 1's point
 * 2.10: only the face opens a folder). Part I moved the menu's call out of tray.rs into face.rs.
 */
export const OPEN_FOLDER_FILES = ['src/start.rs', 'src/face.rs'];

/** Stage 1's development texts. */
const STAGE1_DEV_TEXTS = ['rws-dev', 'development key', '--dev', '(dev)', 'Pretend the PC is locked', 'Drop the link for', 'dev-ntfy'];
/**
 * The texts that stand in for what only the owner at the PC, or Windows, may do. `bond no`, the
 * stand-in for Doesn't match, joined in build step 4.
 */
export const TEST_COMMAND_TEXTS = [
  'bond matches', 'bond reset', 'allow on', 'allow off', 'control stop', 'front admin', 'hotkey taken', 'hotkey free', 'bond no',
  // Full access, build step 1, Part D: the face's end, a pretend Stop RigWake Screen, and wake.
  'face gone', 'face sleep', 'wake now',
  // Part E: a pretend click on either of the ask's buttons.
  'ask yes', 'ask no',
  // Part F: a pretend change of the input desktop, which only Windows makes.
  'desktop prompt', 'desktop lock', 'desktop signin', 'desktop normal',
  // Step 2's Part B: the face misbehaving, a hung window, a flood of lines, a late answer.
  'face freeze', 'face flood', 'face late',
  // Part C: the core's own read of the lock says locked, and Windows' own answer again.
  'lock read on', 'lock read off',
  // Step 3's Part B: a thread's move to another desktop, which only Windows refuses.
  'move fail input', 'move fail capture', 'move ok',
  // Part C: the stop keys refused on the secure desktop, and a first press heard there.
  'stopkey secure none', 'stopkey secure ok', 'stopkey heard',
  // Part G: the face's window asked to close, which only something outside does.
  'face close',
  // Stage 3, build step 1, Part A: the owner's untick of Allow away from home. Step 2's Part C took
  // `away on` out: nothing ticks the switch but an ask's answer (rule 9). Its Part E took `code ok`
  // out: the real code stands where it stood in.
  'away off',
  // Stage 3, build step 2, Part A: the pretend press of the tray's Allow away from home, and the
  // ask's pretend clicks on its three answers for how long (1 day, 1 week, Until I untick it) and on
  // the code window's Done.
  'away ask', 'ask day', 'ask week', 'ask open', 'ask done',
  // The unlock plan, part H6: the owner's two clicks on Lock the PC after away control. Ticked it
  // only asks; unticked it ticks. No command unticks it: only the ask's yes does.
  'endlock ask', 'endlock on',
  // The Timer: the owner's click on "Clear the timer".
  'timer clear',
];

/**
 * Step 2's Part D: the development build's own test commands of fixed words. They stand in for
 * nothing the owner does, so no rule keeps them whole strings; the installed build holds none of
 * them, `reach full` and `pause old` among them.
 */
const FULL_ACCESS_DEV_COMMANDS = [
  'lock on', 'lock off', 'secure on', 'secure off', 'reach normal', 'reach full', 'pause old', 'pause new', 'chaos off',
];
export const DEV_COMMAND_TEXTS = [
  ...FULL_ACCESS_DEV_COMMANDS,
  // Stage 3, build step 1, Part A: a phone that is away or near, three made-up knocks, and the
  // helper that reads form 1 only, as 0.4.0 does.
  'phone far', 'phone near', 'knock bad', 'form old', 'form new',
  // Stage 3, build step 2, Part A: the end time is now, the pass's 90 s are over, and "Still
  // there?" in 10 s and 5 s in place of 10 minutes and 60 s.
  'away end', 'pass late', 'still soon',
  // The unlock plan, part H6: which key's press opens the pretend PIN box.
  'lock opens ctrl', 'lock opens space', 'lock opens none',
];

/**
 * Step 3's security review, note 26: the pipe's word for the test command `face close`. No whole
 * string rule for it: on the pipe it is inside a line.
 */
export const DEV_WIRE_TEXTS = ['dev_close'];

/**
 * Stage 3, build step 1, Part A: the development build's own texts of the away path. The stand-in
 * for the site's outside address, at /dev-outside on the local server. Build step 2, Part A: the
 * text the development build's fixed away code is made under, as its pairing is fixed.
 */
export const STAGE3_DEV_TEXTS = ['dev-outside', 'development away code'];

/** Every development text: none may be in the installed build. */
export const DEV_TEXTS = [
  ...STAGE1_DEV_TEXTS, 'input is drawn here', 'development bond', ...TEST_COMMAND_TEXTS, ...DEV_COMMAND_TEXTS, ...DEV_WIRE_TEXTS, ...STAGE3_DEV_TEXTS,
];

/**
 * The development texts the development build holds today, so the fence wants each of them there.
 * Each joined this list in the build step that added it: since build step 4, all of them. Stage 3's
 * join it part by part, each with the part of build step 1 that adds it to the source.
 */
export const DEV_TEXTS_BUILT = [
  ...STAGE1_DEV_TEXTS, 'development bond', 'allow on', 'allow off', 'control stop', 'hotkey taken', 'hotkey free',
  'input is drawn here', 'front admin', 'bond matches', 'bond reset', 'bond no', 'face gone', 'face sleep', 'wake now',
  'ask yes', 'ask no', 'desktop prompt', 'desktop lock', 'desktop signin', 'desktop normal',
  'face freeze', 'face flood', 'face late', 'lock read on', 'lock read off', 'move fail input', 'move fail capture', 'move ok',
  'stopkey secure none', 'stopkey secure ok', 'stopkey heard', 'face close',
  ...FULL_ACCESS_DEV_COMMANDS, ...DEV_WIRE_TEXTS,
  // Stage 3, build step 1, Part G: the stand-in for the outside address, and the stand-in for the
  // owner's untick of Allow away from home (`away on` left with step 2's Part C).
  'dev-outside', 'away off',
  // Stage 3, build step 1, Part H: a phone away from home, three bad knocks, and a helper that meets
  // the page as 0.4.0 did (`code ok` left with step 2's Part E).
  'phone far', 'phone near', 'knock bad', 'form old', 'form new',
  // Stage 3, build step 2, Part D: the pretend press of Allow away from home, the ask's pretend
  // clicks on its three answers and on Done, and the text the fixed away code is drawn from.
  'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'development away code',
  // Stage 3, build step 2, Part I: the development build's own three, the end time now, the pass's
  // 90 s over and "Still there?" soon. With them the list is closed: every development text is built.
  'away end', 'pass late', 'still soon',
  // The unlock plan, part H6: the end lock's two clicks, and the pretend PIN box's three.
  'endlock ask', 'endlock on', 'lock opens ctrl', 'lock opens space', 'lock opens none',
  // The Timer: the click on "Clear the timer".
  'timer clear',
];

/**
 * Stage 3, build step 2, Part A: three of the away path's log words, which the installed program
 * must hold once step 2 is built, so the away path is seen to be in it and not left to the
 * development build alone (the plan's reading 3). None is a development text.
 * Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md, "The fence".
 */
export const INSTALLED_AWAY_TEXTS = ['away_code', 'lock_again', 'port_taken'];
/**
 * The words of INSTALLED_AWAY_TEXTS that the installed build holds today, so the fence wants each
 * of them there. Each joins with the part of step 2 that puts it in the installed build: Part C's
 * `port_taken`, the forwarded socket's failed bind, as the widened gate brings it in; Part F's
 * `lock_again`, the log line of the lock an away chain owes at its end; and, closing the list with
 * Part I, `away_code`, the log line of a code tried, built since Part E. All three are wanted now.
 */
export const INSTALLED_AWAY_TEXTS_BUILT = ['away_code', 'lock_again', 'port_taken'];
/**
 * The unlock plan, part H6: the log words of Unlock and of the lock at the end's setting, which the
 * installed program must hold, so both are seen to be in it and not left to the development build
 * alone. Each is the page's word too. None is a development text.
 * Plan: docs/superpowers/plans/2026-12-22-rigwake-screen-unlock-and-end-lock.md, "H6".
 */
export const INSTALLED_UNLOCK_TEXTS = ['lock_open', 'end_lock'];

/**
 * The kinds of program:
 * - dev: the development build;
 * - installed: the installed build, the only one that may have the real sink;
 * - test: the test programs;
 * - probe: (added at the review) the layout probe, a small C program that screen.ps1 layout
 *   builds with MinGW's gcc and runs;
 * - proof: the system proof, rigwake-system-proof.exe from proofs/system-proof (Proof S). It must
 *   import PROOF_ONLY, and holds no input call, no window, no open of another program, no
 *   development text, no never name, none of SYSTEM_NEVER and none of PROOF_NEVER. Its DLLs are an
 *   allowlist (PROOF_DLLS), and from six of them it may import only the names of PROOF_NAMES.
 */
export const ROLES = ['dev', 'installed', 'test', 'probe', 'proof'];

/**
 * One name each kind is known to import. A reader that finds nothing therefore fails. The probe
 * gets SetUnhandledExceptionFilter from MinGW's own start-up code, whatever the C file holds. The
 * proof's is its first call as a service, and so is the installed program's since step 2's
 * security review (finding 4) took its named lock, and with it CreateMutexW, away.
 */
export const KNOWN_IMPORT = {
  dev: 'CreateMutexW', installed: 'StartServiceCtrlDispatcherW', test: 'CreateMutexW', probe: 'SetUnhandledExceptionFilter',
  proof: 'StartServiceCtrlDispatcherW',
};

/**
 * Step 2's security review, finding 4: the installed program makes no mutex, so its core takes no
 * named lock that a normal program could make first and so keep every core down. One core at a
 * time is the service's. The development build keeps its own lock in the user's session space.
 */
export const INSTALLED_NO_LOCK = ['CreateMutexW', 'CreateMutexA', 'CreateMutexExW', 'CreateMutexExA'];

/**
 * The only DLLs the layout probe may import from: KERNEL32 and the C runtime, the older one
 * (msvcrt) or the newer one's parts. It needs nothing else to print a few sizes.
 */
const PROBE_DLLS = [/^kernel32\.dll$/, /^msvcrt\.dll$/, /^api-ms-win-crt-[a-z]+-l1-1-0\.dll$/];

/**
 * The only DLLs the system proof may import from, in lower case: exactly the nine the built proof
 * holds, fixed at Part B from its optimised build (screen.ps1 builds it with link-time
 * optimisation, so only what it uses is imported). Each with what needs it, from the plan's "What
 * the program does".
 */
export const PROOF_DLLS = [
  // Rust's own runtime (threads, files, the clock), the waits for a child, and the session at the
  // PC's screen (WTSGetActiveConsoleSessionId lives in kernel32); the NVIDIA file is loaded
  // through it from System32.
  'kernel32.dll',
  // Rust's own file writes and its error numbers: only the names of PROOF_NAMES.
  'ntdll.dll',
  // The C runtime the GNU toolchain links.
  'msvcrt.dll',
  // Rust's own locks (WaitOnAddress and its wakes).
  'api-ms-win-core-synch-l1-2-0.dll',
  // "tells Windows it runs", "copies its own token, sets that session", "starts, with that token":
  // only the names of PROOF_NAMES.
  'advapi32.dll',
  // "opens the secure desktop by name, moves there", the input desktop's name, the stop keys and
  // the thread's own messages, and the capture's monitor size: only the names of PROOF_NAMES.
  'user32.dll',
  // "makes the Gpu, the capture and an encoder": only the names of PROOF_NAMES.
  'd3d11.dll', 'dxgi.dll',
  // The windows library's own error type, which every call in win.rs returns: only the three
  // names of PROOF_OLEAUT32.
  'oleaut32.dll',
];
/** The only names the system proof may import from oleaut32.dll: the windows library's error type reads its words. */
export const PROOF_OLEAUT32 = ['GetErrorInfo', 'SysFreeString', 'SysStringLen'];

/**
 * The only names the system proof may import from each of these six DLLs, exactly those of the
 * built program (added at the review of Proof S, as PROOF_OLEAUT32 was for oleaut32). Each with
 * what needs it. Any other name from one of them fails the role.
 */
export const PROOF_NAMES = {
  'advapi32.dll': [
    'StartServiceCtrlDispatcherW', // the service hands itself to Windows
    'RegisterServiceCtrlHandlerExW', // it takes Windows' stop
    'SetServiceStatus', // "tells Windows it runs", "tells Windows it stopped"
    'OpenProcessToken', // its own token, and the probe's, opened
    'GetTokenInformation', // "logs its account and session"
    'IsWellKnownSid', // whether that account is the system's
    'DuplicateTokenEx', // "copies its own token"
    'SetTokenInformation', // "sets that session in the copy"
    'CreateProcessAsUserW', // "starts, with that token", the probe
  ],
  'user32.dll': [
    'OpenDesktopW', // stop thread B "opens the secure desktop by name"
    'SetThreadDesktop', // B's move there, and the capture thread's moves
    'OpenInputDesktop', // the desktop that takes input, for the moves and the watcher
    'GetUserObjectInformationW', // the input desktop's name, read as one of the fixed words
    'CloseDesktop', // each desktop handle closed
    'RegisterHotKey', // "registers the four forms with no window"
    'UnregisterHotKey', // the forms given back
    'PeekMessageW', // "A stop key heard": the thread's own messages, read with no window
    'EnumDisplaySettingsW', // the helper's Gpu reads the monitor's size
    'SetProcessDpiAwarenessContext', // the helper's Gpu reads that size in real pixels
  ],
  'ntdll.dll': [
    'NtWriteFile', // Rust's own writes of the log lines
    'RtlNtStatusToDosError', // Rust's own error numbers
  ],
  'd3d11.dll': [
    'D3D11CreateDevice', // the helper's Gpu: "makes the Gpu"
  ],
  'dxgi.dll': [
    'CreateDXGIFactory1', // the helper's Gpu finds the main monitor; the capture comes from it
  ],
  'oleaut32.dll': PROOF_OLEAUT32,
};

/** Fewer DLLs than this means objdump has not really read the program (stage 1 counted 22 and 23). */
export const MIN_DLLS = 10;

// ---- Reader 1: objdump's listing ----------------------------------------------------------

const IMPORT_TABLES = 'The Import Tables (interpreted .idata section contents)';
const DELAY_ENTRY = /^Entry d ([0-9a-f]+) ([0-9a-f]+) Delay Import Directory\s*$/;
const TABLE_HEAD_1 = /^\s+vma:\s+Hint\s+Time\s+Forward\s+DLL\s+First\s*$/;
const TABLE_HEAD_2 = /^\s+Table\s+Stamp\s+Chain\s+Name\s+Thunk\s*$/;
const DESCRIPTOR = /^\s+[0-9a-f]+\t[0-9a-f]+ [0-9a-f]+ [0-9a-f]+ [0-9a-f]+ [0-9a-f]+\s*$/;
/** The all-zero row that ends the import tables. */
const CLOSING_ROW = /^\s+[0-9a-f]+\t0+ 0+ 0+ 0+ 0+\s*$/;
const DLL_NAME = /^\s+DLL Name: (\S+)\s*$/;
const MEMBER_HEAD = /^\s+vma:\s+Ordinal\s+Hint\s+Member-Name\s+Bound-To\s*$/;
const BY_NAME = /^\s+[0-9a-f]+\s+<none>\s+[0-9a-f]{4}\s+(\S+)\s*$/;
const BY_ORDINAL = /^\s+[0-9a-f]+\s+(\d+)\s/;

/**
 * Reads objdump -p's listing: the DLLs (lower-case name to the name as listed) and the imported
 * names (name to the lower-case DLLs it comes from), with every problem that stops a sure reading.
 */
export function readListing(listing) {
  const dlls = new Map();
  const imports = new Map();
  const problems = [];
  if (typeof listing !== 'string' || listing.trim() === '') {
    return { dlls, imports, problems: ['there is no listing from objdump'] };
  }
  const lines = listing.split(/\r?\n/);
  // objdump -p lists no delay-loaded import by name, so a program that has any can't be read.
  const delay = lines.map((line) => line.match(DELAY_ENTRY)).find(Boolean);
  if (!delay) problems.push('the listing has no line for the delay import directory');
  else if (/[^0]/.test(delay[1]) || /[^0]/.test(delay[2])) problems.push('the program has delay-loaded imports, which objdump -p does not list');
  const start = lines.findIndex((line) => line.trim() === IMPORT_TABLES);
  if (start < 0) {
    problems.push('the listing has no import tables');
    return { dlls, imports, problems };
  }
  let dll = null;
  // The tables end with an all-zero row. Without it the listing may be cut short, and whatever
  // was cut (an import by ordinal, say) would go unjudged.
  let closed = false;
  for (const line of lines.slice(start + 1)) {
    if (/^\S/.test(line)) break; // the next section starts at the left edge
    if (line.trim() === '') continue;
    if (closed) {
      problems.push(`a line after the import tables' closing row: "${line.trim()}"`);
      continue;
    }
    if (TABLE_HEAD_1.test(line) || TABLE_HEAD_2.test(line) || MEMBER_HEAD.test(line)) continue;
    if (DESCRIPTOR.test(line)) {
      dll = null; // each DLL's names follow its own "DLL Name" line
      closed = CLOSING_ROW.test(line);
      continue;
    }
    const named = line.match(DLL_NAME);
    if (named) {
      dll = named[1].toLowerCase();
      if (!dlls.has(dll)) dlls.set(dll, named[1]);
      continue;
    }
    const member = line.match(BY_NAME);
    if (member && dll) {
      if (!imports.has(member[1])) imports.set(member[1], new Set());
      imports.get(member[1]).add(dll);
      continue;
    }
    if (member) {
      problems.push(`an unreadable line in the import tables, an import listed before any DLL: "${line.trim()}"`);
      continue;
    }
    const ordinal = line.match(BY_ORDINAL);
    if (ordinal) {
      problems.push(`imports by ordinal (${ordinal[1]}) from ${dll ?? 'no DLL'}: neither reader can name it`);
      continue;
    }
    problems.push(`an unreadable line in the import tables: "${line.trim()}"`);
  }
  if (!closed) problems.push('the import tables end early: no closing all-zero row, so the listing may be cut short');
  return { dlls, imports, problems };
}

// ---- Reader 2: the file's bytes -------------------------------------------------------------

/** 1 for the bytes a name is made of: letters, digits and the underscore. */
const WORD = new Uint8Array(256);
for (const c of '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_') WORD[c.charCodeAt(0)] = 1;

const hashOf = (name) => {
  let h = 0;
  for (let i = 0; i < name.length; i++) h = (Math.imul(h, 31) + name.charCodeAt(i)) | 0;
  return h;
};

/**
 * Which of `names` stand alone in `bytes` as ASCII words (not inside a longer name). One pass over
 * the file, so a 300 MB test program costs about a second. Used only where a whole word is the
 * stricter reading: that every name objdump lists is in the bytes. A name the program must not
 * hold is looked for by the plain search below.
 */
function asciiWords(bytes, names) {
  const wanted = new Map();
  let shortest = Infinity;
  let longest = 0;
  for (const name of names) {
    const h = hashOf(name);
    if (!wanted.has(h)) wanted.set(h, []);
    wanted.get(h).push(name);
    shortest = Math.min(shortest, name.length);
    longest = Math.max(longest, name.length);
  }
  const found = new Set();
  const end = bytes.length;
  let start = -1;
  let h = 0;
  for (let i = 0; i <= end; i++) {
    const c = i < end ? bytes[i] : 0;
    if (WORD[c] === 1) {
      if (start < 0) {
        start = i;
        h = 0;
      }
      h = (Math.imul(h, 31) + c) | 0;
      continue;
    }
    if (start < 0) continue;
    const length = i - start;
    if (length >= shortest && length <= longest) {
      const candidates = wanted.get(h);
      if (candidates) {
        const text = bytes.toString('latin1', start, i);
        for (const name of candidates) if (name === text) found.add(name);
      }
    }
    start = -1;
  }
  return found;
}

/**
 * Whether `name` is in `bytes` by a plain search, in one encoding ('latin1' for ASCII, 'utf16le'),
 * whatever is round it: Rust keeps its texts with no NUL between them, so a name kept as text often
 * touches its neighbours. A hit that is part of one of the name's LONGER_NAMES is that other name,
 * and is passed over.
 */
function plainIn(bytes, name, encoding) {
  const needle = Buffer.from(name, encoding);
  const longer = (LONGER_NAMES[name] ?? []).map((other) => {
    const whole = Buffer.from(other, encoding);
    return { whole, offset: whole.indexOf(needle) };
  });
  const inLonger = (at) => longer.some(({ whole, offset }) =>
    at - offset >= 0 && bytes.subarray(at - offset, at - offset + whole.length).equals(whole));
  for (let at = bytes.indexOf(needle); at >= 0; at = bytes.indexOf(needle, at + 1)) {
    if (!inLonger(at)) return true;
  }
  return false;
}

/** A GUID's 16 bytes as Windows keeps them: the first three parts little-endian, the rest as written. */
function guidBytes(text) {
  const b = Buffer.from(text.replace(/-/g, ''), 'hex');
  return Buffer.concat([Buffer.from(b.subarray(0, 4)).reverse(), Buffer.from(b.subarray(4, 6)).reverse(),
    Buffer.from(b.subarray(6, 8)).reverse(), b.subarray(8)]);
}

/** Whether `text` is in `bytes`, as UTF-8 and as UTF-16, exactly as written. */
const textIn = (bytes, text) => ({
  ascii: bytes.indexOf(Buffer.from(text, 'utf8')) >= 0,
  wide: bytes.indexOf(Buffer.from(text, 'utf16le')) >= 0,
});

/**
 * Whether each of `texts` is in `bytes` in any case, as ASCII and as UTF-16. The file is lowered a
 * piece at a time into one scratch buffer, so a large program isn't copied whole.
 */
function caselessIn(bytes, texts) {
  const found = new Map(texts.map((text) => [text, { ascii: false, wide: false }]));
  const needles = texts.flatMap((text) => {
    const low = text.toLowerCase();
    return [[text, 'ascii', Buffer.from(low, 'latin1')], [text, 'wide', Buffer.from(low, 'utf16le')]];
  });
  const overlap = Math.max(...needles.map(([, , needle]) => needle.length)) - 1;
  const piece = 1 << 24;
  const scratch = Buffer.alloc(Math.min(bytes.length, piece + overlap));
  for (let offset = 0; offset < bytes.length; offset += piece) {
    const length = Math.min(bytes.length - offset, piece + overlap);
    for (let i = 0; i < length; i++) {
      const c = bytes[offset + i];
      scratch[i] = c >= 0x41 && c <= 0x5a ? c + 0x20 : c;
    }
    const view = scratch.subarray(0, length);
    for (const [text, how, needle] of needles) {
      if (!found.get(text)[how] && view.indexOf(needle) >= 0) found.get(text)[how] = true;
    }
  }
  return found;
}

// ---- The judging ----------------------------------------------------------------------------

/** At most this many "readers disagree" lines for names on no list; then a count. */
const MOST_LISTED = 5;

/**
 * Judges one program. `role` is one of ROLES; `realSink` says the installed program was built
 * with the `inject` feature; `listing` is objdump -p's output; `bytes` the file.
 * Returns { pass, reasons, dlls, imports }: it passes only when there is no reason at all.
 * The probe is judged by the same lists and readers, with a DLL allowlist in place of the count
 * of DLLs, and no tray window or development texts to look for. The system proof is judged as
 * ROLES says, with an allowlist of its own (PROOF_DLLS). `awayTexts` are the away path's words the
 * installed program must hold: INSTALLED_AWAY_TEXTS_BUILT, which the command line always uses; the
 * tests may hand in the whole list. `site` is the site's host, read from SITE_SOURCE: an installed
 * program is judged with it and fails without it; no other kind is.
 */
export function judgeProgram({ role, realSink = false, listing, bytes, awayTexts = INSTALLED_AWAY_TEXTS_BUILT, site } = {}) {
  if (!ROLES.includes(role)) {
    return { pass: false, reasons: [`unknown kind of program "${role}": it must be ${ROLES.join(', ')}`], dlls: 0, imports: 0 };
  }
  const reasons = [];
  if (realSink && role !== 'installed') reasons.push(`only the installed program can be built with the real sink, not a ${role} program`);
  const hasSite = typeof site === 'string' && site !== '';
  if (role === 'installed' && !hasSite) reasons.push(NO_SITE_HOST);

  const read = readListing(listing);
  reasons.push(...read.problems);
  const found = read.problems.every((problem) => !problem.includes('no import tables') && !problem.includes('no listing'));
  if (role === 'probe') {
    for (const [low, name] of read.dlls) {
      if (!PROBE_DLLS.some((re) => re.test(low))) reasons.push(`imports from ${name}: the layout probe may import only from KERNEL32 and the C runtime`);
    }
  } else if (role === 'proof') {
    for (const [low, name] of read.dlls) {
      if (!PROOF_DLLS.includes(low)) reasons.push(`imports from ${name}: the system proof may import only from the DLLs on its list (PROOF_DLLS)`);
    }
    for (const [imported, dlls] of read.imports) {
      for (const dll of dlls) {
        const names = Object.hasOwn(PROOF_NAMES, dll.toLowerCase()) ? PROOF_NAMES[dll.toLowerCase()] : null;
        if (names && !names.includes(imported)) {
          reasons.push(`imports ${imported} from ${dll}: the system proof may import only ${names.join(', ')} from it (PROOF_NAMES)`);
        }
      }
    }
  } else if (found && read.dlls.size < MIN_DLLS) {
    reasons.push(`the listing names ${read.dlls.size} DLLs, fewer than ${MIN_DLLS}: objdump has not read the program`);
  }

  let readable = true;
  if (!bytes || bytes.length === 0) {
    reasons.push('there are no bytes to read');
    readable = false;
  } else if (bytes[0] !== 0x4d || bytes[1] !== 0x5a) {
    reasons.push('the file is not a program: it does not start with "MZ"');
    readable = false;
  }

  const imported = read.imports;
  const listed = [...NEVER_FUNCTIONS, ...NEVER_ADDED, ...REAL_ONLY, ...OWN_WINDOW_ONLY, ...Object.values(KNOWN_IMPORT), ...PROOF_ONLY, ...INSTALLED_MUST];
  const plain = [...imported.keys()].filter((name) => /^\w+$/.test(name));
  const words = readable ? asciiWords(bytes, new Set([...plain, ...listed])) : new Set();
  const from = (name) => [...imported.get(name)].join(', ');

  // The readers must agree on every name objdump lists. A name that isn't a plain word (none is
  // today) is looked for as written with its ending NUL.
  if (readable) {
    const held = (name) => (/^\w+$/.test(name) ? words.has(name) : bytes.indexOf(Buffer.from(`${name}\0`, 'latin1')) >= 0);
    const missing = [...imported.keys()].filter((name) => !held(name));
    for (const name of missing.slice(0, MOST_LISTED)) reasons.push(`the readers disagree: objdump lists ${name} but the bytes don't hold it`);
    if (missing.length > MOST_LISTED) reasons.push(`the readers disagree on ${missing.length - MOST_LISTED} more names`);
  }

  /** A name this program must not hold, by either reader, in either encoding, found by a plain search. */
  const absent = (name, why) => {
    if (imported.has(name)) reasons.push(`imports ${name} (from ${from(name)}): ${why}`);
    else if (readable && plainIn(bytes, name, 'latin1')) reasons.push(`holds ${name} as text, but does not import it: ${why}`);
    if (readable && plainIn(bytes, name, 'utf16le')) reasons.push(`holds ${name} as UTF-16 text: ${why}`);
  };
  /** A name this program must import, seen by both readers. */
  const present = (name, why) => {
    if (imported.has(name)) return; // the bytes' side is the check above
    const text = words.has(name) ? '; the bytes hold it as text, so the readers disagree' : '';
    reasons.push(`does not import ${name}, ${why}${text}`);
  };

  const neverNames = [...NEVER_FUNCTIONS, ...NEVER_ADDED];
  if (role === 'proof') {
    // The proof moves a thread to the secure desktop and holds the stop keys there: SetThreadDesktop
    // and RegisterHotKey are its own (PROOF_ONLY), and it sends no input and locks nothing.
    for (const name of neverNames) absent(name, 'it is on the never list');
    for (const name of REAL_ONLY.filter((n) => !PROOF_ONLY.includes(n))) absent(name, 'a real sink name, which the system proof never holds');
    for (const name of SYSTEM_NEVER) absent(name, 'it is on the system part\'s never list');
    for (const name of PROOF_NO_WINDOW) absent(name, 'the system proof has no window and posts no message');
    for (const name of PROOF_NO_OTHER) absent(name, 'the system proof opens no other program, only its own token');
    for (const name of PROOF_NEVER) {
      absent(name, 'the system proof starts no program but by CreateProcessAsUserW, makes no pipe, and opens, ends or lists no other program or thread');
    }
    for (const name of PROOF_ONLY) present(name, 'which the system proof needs');
    for (const name of INSTALLED_MUST.filter((n) => !PROOF_ONLY.includes(n))) absent(name, 'only the installed build may hold it');
  } else {
    for (const name of neverNames) absent(name, 'it is on the never list');
    if (role === 'installed' && realSink) {
      for (const name of REAL_ONLY) present(name, 'which the real sink needs');
    } else {
      for (const name of REAL_ONLY) absent(name, 'a real sink name, and this program is built without the real sink');
    }
    // Step 2's Part A: SYSTEM_NEVER for every kind of program, not the proof's alone.
    for (const name of SYSTEM_NEVER) absent(name, 'it is on the system part\'s never list');
    // The installed build's own names: from Part J it must hold each, and every other kind is
    // refused them. But the standard library's own three in the programs that hold them today
    // (STD_START_NAMES).
    if (role === 'installed') {
      for (const name of INSTALLED_MUST) present(name, `which the installed build needs (${INSTALLED_ONLY[name]?.file ?? INSTALLED_SHARED[name].files.join(' and ')})`);
      for (const name of INSTALLED_NO_LOCK) absent(name, 'the installed core takes no named lock a normal program could take first; one core at a time is the service\'s');
    } else {
      const std = role === 'dev' || role === 'test' ? STD_START_NAMES : [];
      for (const name of INSTALLED_MUST.filter((n) => !std.includes(n))) absent(name, 'only the installed build may hold it');
    }
    // The proof's own names, but those the lists above judge already.
    for (const name of PROOF_ONLY.filter((n) => !REAL_ONLY.includes(n) && !INSTALLED_ONLY_NAMES.includes(n))) {
      absent(name, 'only the system proof may hold it');
    }
    // Part E: the development and the installed build read and write no registry.
    if (role === 'dev' || role === 'installed') {
      for (const name of [...imported.keys()].filter((n) => REGISTRY_IMPORT.test(n) && !REGISTRY_CALLS.includes(n))) {
        reasons.push(`imports ${name} (from ${from(name)}): a registry call, and no helper reads or writes the registry`);
      }
      for (const name of REGISTRY_CALLS) absent(name, 'a registry call, and no helper reads or writes the registry');
    }
    // Stop 3: from ntdll only the seven names of Rust's own standard library.
    if (role === 'dev' || role === 'installed') {
      for (const [name, dlls] of imported) {
        for (const dll of dlls) {
          if (stem(dll) === 'ntdll' && !NTDLL_NAMES.includes(name)) {
            reasons.push(`imports ${name} from ${dll}: a helper may import from ntdll only the seven names of Rust's own standard library (${NTDLL_NAMES.join(', ')})`);
          }
        }
      }
    }
  }
  // An installed-only name comes from the DLL Windows exports it from, and no other.
  for (const name of INSTALLED_MUST.filter((n) => imported.has(n))) {
    const own = installedDll(name);
    for (const dll of imported.get(name)) {
      if (dll !== own) reasons.push(`imports ${name} from ${dll}: the call the plan names is Windows' own, from ${own}`);
    }
  }
  for (const name of TOKEN_RIGHTS_NEVER) absent(name, "it switches a token's rights on, which no program does");
  if (role === 'dev' || role === 'installed') for (const name of OWN_WINDOW_ONLY) present(name, 'which the tray uses for its own window');
  present(KNOWN_IMPORT[role], `the import every ${role} program is known to have: a reader that finds nothing fails`);

  for (const name of imported.keys()) {
    if (NEVER_IMPORT_PATTERN.test(name) && !neverNames.includes(name)) {
      reasons.push(`imports ${name} (from ${from(name)}): its name marks one of Windows' injection or hook calls`);
    }
  }
  const importsFrom = new Set([...read.dlls.keys()].map(stem));
  for (const [low, name] of read.dlls) {
    if (NEVER_DLL_STEMS.includes(stem(low))) reasons.push(`imports from ${name}: a never DLL`);
  }
  for (const name of imported.keys()) {
    if (NEVER_TEXTS.some((text) => name.toLowerCase().includes(text.toLowerCase()))) reasons.push(`imports ${name}, which names a never text`);
  }
  if (readable) {
    const clsids = Object.entries(NEVER_CLSIDS);
    const caseless = caselessIn(bytes, [...NEVER_DLL_STEMS, ...NEVER_TEXTS, ...clsids.map(([, id]) => id)]);
    for (const dll of NEVER_DLL_STEMS) {
      const seen = caseless.get(dll);
      if (seen.ascii && !importsFrom.has(dll)) reasons.push(`names the never DLL ${dll} as text`);
      if (seen.wide) reasons.push(`names the never DLL ${dll} as UTF-16 text`);
    }
    for (const text of NEVER_TEXTS) {
      const seen = caseless.get(text);
      if (seen.ascii) reasons.push(`holds the text ${text} (${NEVER_TEXT_WHY[text]}), in some case`);
      if (seen.wide) reasons.push(`holds the text ${text} (${NEVER_TEXT_WHY[text]}) as UTF-16 text, in some case`);
    }
    for (const [name, id] of clsids) {
      const why = "UI Automation drives other programs' controls";
      if (bytes.indexOf(guidBytes(id)) >= 0) reasons.push(`holds the class id of ${name}: ${why}`);
      const seen = caseless.get(id);
      if (seen.ascii || seen.wide) reasons.push(`holds the class id of ${name} as text: ${why}`);
    }
    if (role === 'dev') {
      // A text inside a longer one of its LONGER_NAMES is that other text, and does not count.
      for (const text of DEV_TEXTS_BUILT) {
        if (!plainIn(bytes, text, 'utf8') && !plainIn(bytes, text, 'utf16le')) reasons.push(`does not hold the development text "${text}"`);
      }
    }
    // Stage 3, build step 2, Part A: the away path is in the installed build, seen by its words.
    if (role === 'installed') {
      for (const text of awayTexts) {
        const seen = textIn(bytes, text);
        if (!seen.ascii && !seen.wide) reasons.push(`does not hold the away path's word "${text}": the installed build runs the away path's code`);
      }
      for (const text of INSTALLED_UNLOCK_TEXTS) {
        const seen = textIn(bytes, text);
        if (!seen.ascii && !seen.wide) reasons.push(`does not hold the unlock's word "${text}": the installed build has Unlock and the lock at the end's setting`);
      }
      // Step 2's review, finding 1: the one address it asks, as the helper builds it. The reason
      // names no host.
      if (hasSite && !textIn(bytes, `https://${site}${SITE_ASK_PATH}`).ascii) {
        reasons.push(`does not hold the site's own address (https, the host of ${SITE_NAME}, ${SITE_ASK_PATH}) as text: the installed build asks the one site this folder names`);
      }
    }
    if (role === 'installed' || role === 'proof') {
      const where = role === 'proof' ? 'the system proof' : 'the installed build';
      for (const text of DEV_TEXTS) {
        const seen = textIn(bytes, text);
        if (seen.ascii) reasons.push(`holds the development text "${text}" as text: development texts stay out of ${where}`);
        if (seen.wide) reasons.push(`holds the development text "${text}" as UTF-16 text: development texts stay out of ${where}`);
      }
      // The open source plan's step 2: the stand-in for the site's address is in the development
      // build and the tests alone. Not a development text: the development program need not hold it.
      const standIn = textIn(bytes, SITE_STAND_IN);
      if (standIn.ascii) reasons.push(`holds the stand-in for the site's address as text: it is made with the site's own address, read from ${SITE_NAME}`);
      if (standIn.wide) reasons.push(`holds the stand-in for the site's address as UTF-16 text: it is made with the site's own address, read from ${SITE_NAME}`);
    }
  }
  return { pass: reasons.length === 0, reasons, dlls: read.dlls.size, imports: imported.size };
}

// ---- The source scan --------------------------------------------------------------------------
//
// A Node scan and not a Rust test: a Rust test that held these names as text would put them into
// the test program's bytes, and the byte search above would then fail on it.

/** The real sink's files: the only ones that may name a real only call. */
export const INJECT_FILES = ['src/input/inject.rs', 'src/local/hotkey.rs', 'src/local/lock.rs', 'src/local/power.rs'];
/**
 * The Timer's two calls to Windows: the only file that puts the PC to sleep, and the only one whose
 * waitable timer wakes it. The video thread's timer, in every build, is set with its resume flag off.
 */
export const POWER_FILE = 'src/local/power.rs';
const VIDEO_TIMER_FILE = 'src/video/mod.rs';
/** The first line of code of every inject-only file. */
const INJECT_GATE = '#![cfg(feature="inject")]';
/** The one file that may look up a call by name, as today: NVIDIA's encoder is loaded there. */
const LOADER_FILE = 'src/video/nvenc_sys.rs';
/**
 * The one file that may start another program (full access, build step 1, Part D): Explorer for the
 * log folder, and the program itself for a part. Each start there is `Command::new(explorer)` or
 * `Command::new(own)`, each name bound once: `explorer` to Windows' own explorer.exe, `own` to
 * `std::env::current_exe()`.
 */
export const STARTER_FILE = 'src/start.rs';
/**
 * The starter's two starts, each exactly as the fence pins it, from `Command::new` to `.spawn()`
 * (white space aside). Added at step 2's Part A, from step 1's review: no argument, folder,
 * environment or handle can be added to either start by rewording inside the starter. Part I:
 * Explorer is handed no standard handle, so none of the face's own (its pipe ends) can reach it.
 */
export const STARTS = {
  explorer: 'Command::new(explorer).arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()',
  own: 'Command::new(own).arg(part.word()).stdin(Stdio::from(ends.reads)).stdout(Stdio::from(ends.writes)).stderr(Stdio::null()).spawn()',
};
/** The one file that may make a pipe, with the standard library's `std::io::pipe()`. */
export const PIPE_FILE = 'src/pipe.rs';
/**
 * Named pipes and acting under another program's token: no file under src/ may name them, the
 * pipe's file included. A pipe is made only by `std::io::pipe()`, so CreatePipe is here too.
 */
export const PIPE_NEVER = [
  'CreatePipe', 'CreateNamedPipeW', 'CreateNamedPipeA', 'ConnectNamedPipe', 'DisconnectNamedPipe', 'CallNamedPipeW', 'CallNamedPipeA',
  'WaitNamedPipeW', 'WaitNamedPipeA', 'TransactNamedPipe', 'SetNamedPipeHandleState', 'GetNamedPipeClientProcessId',
  'ImpersonateNamedPipeClient', 'ImpersonateLoggedOnUser', 'ImpersonateSelf', 'ImpersonateAnonymousToken', 'RevertToSelf',
];
/**
 * The target check's reads of real windows, pinned to its one file (added at proof 4's review):
 * the input desktop opened, named and closed, and a process and its token opened for the level.
 * Each only reads, but each opens something of Windows', so the reviews read them in one place.
 */
export const TARGET_FILE = 'src/input/target.rs';
export const TARGET_READS = ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop', 'OpenProcess', 'OpenProcessToken'];
/**
 * Added at full access, build step 2, Part G: the token file opens the service's own token to
 * copy it ("its own token copied"), so OpenProcessToken may be named there too. Never OpenProcess:
 * the service opens no other program.
 */
export const TOKEN_READS = ['OpenProcessToken'];
/**
 * Added at step 3's Part A: the desktop file reads the input desktop's name, opens the input
 * desktop for a move and closes its handle (the plan's Part D), so these three may be named there
 * too. Never OpenProcess or OpenProcessToken: it opens no program and no token.
 */
export const DESK_READS = ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop'];

/**
 * Step 3's security review, S2 and notes 24 and 25: what a desktop is opened with, as written. In
 * each file, in code outside its imports, every one of `names` stands only in `texts`, and each of
 * `texts` is there once as soon as one name is (spaces and line ends aside). So a wider right,
 * another control flag, a handle passed on, another desktop's name or a second call fails the scan.
 * The last of the target check's is its tests' own look, with the read right.
 */
export const DESK_PINS = {
  [DESK_FILE]: {
    names: ['TO_STAND_ON', 'TO_LISTEN_ON', 'OpenInputDesktop', 'OpenDesktopW', 'DESKTOP_ACCESS_FLAGS', 'DESKTOP_CONTROL_FLAGS',
      ...DESK_ACCESS_READS, ...DESK_ACCESS_WORDS],
    texts: [
      'const TO_STAND_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS( DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_JOURNALPLAYBACK.0 | DESKTOP_HOOKCONTROL.0 | DESKTOP_JOURNALRECORD.0, );',
      'const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;',
      'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, TO_STAND_ON)',
      'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0)',
    ],
  },
  [TARGET_FILE]: {
    names: ['DESKTOP_ACCESS', 'OpenInputDesktop', 'DESKTOP_CONTROL_FLAGS'],
    texts: [
      'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0);',
      'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS)',
      'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)',
    ],
  },
};

/**
 * Stage 3, build step 1, Part A: the two files of the away path that touch Windows, the forwarded
 * socket's bind and the ask for the outside address. Step 2's Part C widens the gate: each is in
 * both programs that run and in no build with neither feature, so its first line of code is
 * AWAY_GATE (spaces aside).
 * Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md, reading 3.
 */
export const AWAY_FILES = ['src/link/forward.rs', 'src/signal/ask.rs'];
export const AWAY_GATE = '#![cfg(any(feature="dev",feature="inject"))]';
/**
 * Stage 3, build step 2, Part C (reading 3): the away path's files. In them a line behind dev (or
 * behind not dev) stands only on a stand-in: the loopback rules, the fixed port, /dev-outside and
 * the test commands. So the tests, which run with dev, run the code the installed build has. An
 * item behind dev that names the away path (AWAY_DEV_WORDS) must name one of AWAY_STAND_INS too.
 * Both are read as whole words in the item's code, comments and strings left out.
 */
export const AWAY_DEV_FILES = [
  'src/app.rs', 'src/session.rs', 'src/store.rs', 'src/away.rs', 'src/link/rtc.rs', 'src/link/policy.rs', 'src/link/outside.rs',
  'src/link/forward.rs', 'src/link/gate.rs', 'src/link/addresses.rs', 'src/signal/ask.rs', 'src/signal/ntfy.rs',
];
export const AWAY_DEV_WORDS = /\b\w*(?:forward|Forward|knock|Knock|outside|Outside|away|Away|HomeNet|home_allows|Kept|untick|post_text|ASK_TIMES)\w*\b/g;
export const AWAY_STAND_INS = [
  // The loopback rules and the development program's rules.
  'Loopback', 'Development',
  // The fixed port and /dev-outside.
  'DEV_FORWARD_PORT', 'DEV_OUTSIDE',
  // The test commands and what each does.
  'TestCommand', 'AwayOff', 'KnockBad', 'knock_bad', 'bad_knocks', 'signed_knock', 'MADE_UP_HALF', 'SMALLEST_KNOCK',
  'PhoneFar', 'phone_far', 'FormOld', 'form_old',
  // Build step 2, Part I: the end time now, the pass's 90 s over and "Still there?" soon.
  'AwayEnd', 'PassLate', 'StillSoon',
];
/** The rule's word, for the reasons and the tests. */
export const AWAY_DEV_ONLY = 'in the away path\'s files a dev line stands only on the loopback rules, the fixed port, /dev-outside and the test commands';
/** The forwarded socket's file, the only one that may name its exclusive bind and its socket call (reading 6). */
export const FORWARD_FILE = 'src/link/forward.rs';
export const FORWARD_PINS = ['SO_EXCLUSIVEADDRUSE', 'WSASocketW'];
/**
 * Stage 3, build step 2, Part A: texts named in one file alone, looked for in any case in every file
 * read (text to file). The away code's file is kept by store.rs alone (the plan's reading 8). Part C
 * adds the entropy text the code file is protected with, which is store.rs's alone too.
 */
export const AWAY_TEXT_PINS = { 'screen-awaycode.bin': 'src/store.rs', 'rigwake-screen away code v1': 'src/store.rs' };
/**
 * The site's host, the one place the outside address is asked of (rule S7, the plan's reading 4).
 * The open source plan's step 2 took it out of the code: it is written in no file read, in any
 * case. The installed build reads the site's address as it is compiled, from SITE_SOURCE, one file
 * beside the crate that git does not keep, and SITE_FILE alone names that file (SITE_NAME). Every
 * other build has a stand-in at a name no one can hold (SITE_STAND_IN), which SITE_FILE alone names
 * too and no installed program holds. The fence holds no host: it reads the one in SITE_SOURCE,
 * when the file is there, and no reason it gives names the host. Without the file the scan stands
 * for the development build and the tests only; the scan before an installed build fails.
 *
 * Step 2's review, findings 1 and 3. The scan pins where SITE_FILE takes the address from, and a
 * scan of text can't follow all a program does with it. So the built program is judged too: an
 * installed program is judged with the host of SITE_SOURCE and must hold, as text, the one address
 * it asks: https, that host, SITE_ASK_PATH. A program made for another site, or made while the
 * file held something else, fails. And a file that still holds the example's address
 * (SITE_EXAMPLE, what wake/site-address.example.txt shows) is refused like the stand-in.
 */
export const SITE_FILE = 'src/signal/ask.rs';
export const SITE_SOURCE = '../site-address.txt';
export const SITE_NAME = 'site-address.txt';
export const SITE_STAND_IN = 'rigwake.invalid';
export const SITE_EXAMPLE = 'your-site.example';
export const SITE_ASK_PATH = '/api/outside';
/** An installed program judged with no host: the one reason, so the command line can say why instead. */
const NO_SITE_HOST = `is judged with no site's host: the fence reads it from ${SITE_NAME}, and without it no installed program passes`;
/**
 * The form of SITE_SOURCE's text: `https://`, a host name, at most one line end, and nothing else.
 * The host is two or more labels with a dot between, each of small letters, digits and hyphens
 * with no hyphen first or last, at most 63 long; the last starts with a letter, so no number
 * address passes; 253 in all at most. The helper's own check (site_len in SITE_FILE) and RigWake
 * Setup's (SiteAddress.targets) read the same form, and one table tests all three
 * (wake/site-address-vectors.json).
 */
export const SITE_FORM = /^https:\/\/(?=[a-z0-9.-]{1,253}(?:\r?\n)?$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\r?\n)?$/;
/**
 * How SITE_FILE has the site's address, each exactly once in its code above its tests (spaces and
 * line ends aside): read from the one file in the installed build, the stand-in in every other.
 */
export const SITE_PINS = [
  `#[cfg(feature = "inject")] const SITE_TEXT: &str = include_str!("../../../${SITE_NAME}");`,
  `#[cfg(not(feature = "inject"))] const SITE_TEXT: &str = "https://${SITE_STAND_IN}";`,
];

/** The host of a site address file's text, or a problem. The problem never holds the text. */
export function siteAddressHost(text) {
  if (typeof text !== 'string' || !SITE_FORM.test(text)) {
    return { problem: `${SITE_NAME} must hold one line like https://your-site.example and nothing else: the scan can't read the site's host` };
  }
  return { host: text.replace(/\r?\n$/, '').slice('https://'.length) };
}

/**
 * The site's host from SITE_SOURCE beside the crate in `dir`: { host }, { missing: true } when
 * there is no such file, or { problem } when its text is not of the form, or is the stand-in or
 * the example, which are no one's site. No problem holds the text.
 */
function readSite(dir) {
  const own = join(dir, SITE_SOURCE);
  if (!existsSync(own)) return { missing: true };
  let text;
  try {
    text = readFileSync(own, 'utf8');
  } catch {
    text = null;
  }
  const read = siteAddressHost(text);
  if (read.problem) return read;
  if (read.host === SITE_STAND_IN) return { problem: `${SITE_NAME} holds the stand-in for the site's address, which is no one's site: write your own site's address there` };
  if (read.host === SITE_EXAMPLE) return { problem: `${SITE_NAME} still holds the example's address, which is no one's site: write your own site's address there` };
  return read;
}
/**
 * The gate, which takes from a stranger only a right link check. Above its test module it forbids
 * unsafe code and holds none of GATE_WORDS, so it can't panic and allocates nothing for a packet.
 * Each word is read as text, comments and strings included, with spaces allowed inside it. Added
 * to the plan's list: unimplemented!, Vec:: and Box::, of the same kinds, and after the step's
 * review to_owned, to_string, collect, Rc and HashMap. The test module is the
 * file's last item, and the gate is one file: no folder src/link/gate/.
 */
export const GATE_FILE = 'src/link/gate.rs';
export const GATE_FORBID = '#![forbid(unsafe_code)]';
export const GATE_WORDS = [
  ['unsafe', /unsafe/g], ['unwrap', /unwrap/g], ['expect(', /expect\s*\(/g], ['panic!', /panic\s*!/g], ['unreachable!', /unreachable\s*!/g],
  ['unimplemented!', /unimplemented\s*!/g], ['todo!', /todo\s*!/g], ['assert', /assert/g], ['vec!', /vec\s*!/g], ['Vec<', /Vec\s*</g],
  ['Vec::', /Vec\s*::/g], ['Box<', /Box\s*</g], ['Box::', /Box\s*::/g], ['String', /String/g], ['format!', /format\s*!/g],
  ['to_vec', /to_vec/g], ['.clone()', /\.\s*clone\s*\(\s*\)/g],
  // The step's review, finding 10, its cheap part: more ways to allocate. Rc is read as a word of
  // its own. Arc is not on the list: the gate's opening comment names the Arc its shared state
  // lives in, which the reader thread holds, not the gate.
  ['to_owned', /to_owned/g], ['to_string', /to_string/g], ['collect', /collect/g], ['Rc', /\bRc\b/g], ['HashMap', /HashMap/g],
];

/**
 * The system proof (Proof S), a crate of its own under proofs/. Its one file of Windows calls,
 * win.rs, is the only one that may name its own calls (PROOF_ONLY), the one start call
 * CreateProcessAsUserW, and four of the target check's reads (PROOF_READS): the input desktop
 * opened, its name read and closed, and its own token opened. Never OpenProcess: the proof opens
 * no other program.
 */
export const PROOF_DIR = 'proofs/system-proof/';
export const PROOF_WIN_FILE = `${PROOF_DIR}src/win.rs`;
export const PROOF_READS = ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop', 'OpenProcessToken'];
/** The proof's one start call. */
const PROOF_START = 'CreateProcessAsUserW';
/** The names the proof's folder may hold at its top. cargo builds or reads others. */
export const PROOF_TOP = ['Cargo.toml', 'Cargo.lock', 'src', 'target', 'out'];
/** The proof's two cargo files, in lower case: read for names, not as Rust. Its Cargo.toml has rules of its own. */
const PROOF_CARGO_FILES = [`${PROOF_DIR}cargo.toml`, `${PROOF_DIR}cargo.lock`];
/** The folders proofs/ may hold: the system proof and the unbuilt av-stub. */
const PROOFS = ['system-proof', 'av-stub'];
/** The DLLs of the never list by their own names, looked for in any case as whole words. */
const NEVER_DLL_WORDS = /\b(win32u|uiautomationcore|oleacc)\b/gi;

/**
 * The names the crate's top level may hold, as it does today. cargo builds or reads others
 * (tests, examples, benches, build.rs, a .cargo folder, another folder Cargo.toml points at), and
 * rustup reads a toolchain file. Added at the review.
 */
export const CRATE_TOP = ['Cargo.toml', 'Cargo.lock', 'README.md', 'src', 'proofs', 'layout', 'res', 'out', 'target'];
/** Files in the crate's folder or any folder above it that change how cargo or rustup builds it. */
const BUILD_SETTINGS = ['.cargo/config', '.cargo/config.toml', 'rust-toolchain', 'rust-toolchain.toml'];

/** The build settings found in `dir` or any folder above it, as full paths. */
function buildSettings(dir) {
  const found = [];
  for (let folder = resolve(dir); ; folder = dirname(folder)) {
    for (const name of BUILD_SETTINGS) if (existsSync(join(folder, name))) found.push(join(folder, name));
    if (dirname(folder) === folder) return found;
  }
}

/**
 * Reads wake/screen as text: every file under src/, proofs/ (but each proof's own target/ and
 * out/ folders, so its Cargo.toml and Cargo.lock are read), layout/ and res/, and Cargo.toml. `top` holds the names at the crate's top level and
 * `dirs` every folder walked, so empty folders count too. `configs` lists the cargo settings and
 * toolchain files in the crate's folder and every folder above it.
 */
export function readCrate(dir) {
  const files = new Map();
  const dirs = new Set();
  const problems = [];
  let top = new Set();
  try {
    top = new Set(readdirSync(dir));
  } catch {
    return { files, dirs, top, configs: [], problems: [`the crate folder can't be read: ${dir}`] };
  }
  const walk = (rel) => {
    dirs.add(rel);
    for (const entry of readdirSync(join(dir, rel), { withFileTypes: true })) {
      const path = `${rel}/${entry.name}`;
      if (entry.isDirectory()) {
        // A proof's build output, proofs/<proof>/target and proofs/<proof>/out, and nothing deeper.
        const output = rel.startsWith('proofs/') && rel.split('/').length === 2 && ['target', 'out'].includes(entry.name);
        if (!output) walk(path);
      } else if (entry.isFile()) {
        files.set(path, readFileSync(join(dir, path), 'utf8'));
      } else {
        problems.push(`${path} is neither a file nor a folder, so the scan can't read it`);
      }
    }
  };
  for (const name of ['src', 'proofs', 'layout', 'res']) if (top.has(name)) walk(name);
  if (top.has('Cargo.toml')) files.set('Cargo.toml', readFileSync(join(dir, 'Cargo.toml'), 'utf8'));
  // Stage 3, build step 2, Part A, as the open source plan's step 2 left it: the site's host, from
  // the one file beside the crate. With no such file there is no host: the scan then stands for the
  // development build and the tests, and the command line fails before an installed build. A file
  // that is not of the form, or that holds the stand-in or the example, is a problem.
  const read = readSite(dir);
  if (read.problem) problems.push(read.problem);
  return { files, dirs, top, configs: buildSettings(dir), problems, site: read.host };
}

/** Line number (from 1) of `index` in `text`. */
const lineAt = (text, index) => text.slice(0, index).split('\n').length;

/**
 * The string literals of Rust source, with the line each starts on: "...", r"...", r#"..."#, and
 * the b and c kinds of each. Comments, char literals and lifetimes are passed over. The text is
 * as written: escapes are not undone.
 */
export function rustStrings(text) {
  return lexRust(text).strings;
}

/**
 * Rust source with its comments, string literals and char literals blanked, each character but a
 * line end turned to a space: what is left is code, at the same places and on the same lines.
 * Added at full access, build step 2, Part A, for the rules that read code only.
 */
export function rustCode(text) {
  let out = '';
  let at = 0;
  for (const [start, end] of lexRust(text).blanks) {
    out += text.slice(at, start) + text.slice(start, end).replace(/[^\n]/g, ' ');
    at = end;
  }
  return out + text.slice(at);
}

/**
 * The one reading of Rust source behind rustStrings and rustCode: the string literals with their
 * lines, and the places of every comment, string literal and char literal, in order.
 */
function lexRust(text) {
  const strings = [];
  const blanks = [];
  const ident = /[A-Za-z0-9_]/;
  let i = 0;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === '/' && text[i + 1] === '/') {
      const from = i;
      while (i < n && text[i] !== '\n') i++;
      blanks.push([from, i]);
    } else if (c === '/' && text[i + 1] === '*') {
      const from = i;
      let depth = 1;
      i += 2;
      while (i < n && depth > 0) {
        if (text[i] === '/' && text[i + 1] === '*') { depth++; i += 2; } else if (text[i] === '*' && text[i + 1] === '/') { depth--; i += 2; } else i++;
      }
      blanks.push([from, Math.min(i, n)]);
    } else if (/[A-Za-z_]/.test(c)) {
      let j = i;
      while (j < n && ident.test(text[j])) j++;
      const word = text.slice(i, j);
      if (['r', 'br', 'cr'].includes(word) && (text[j] === '"' || text[j] === '#')) {
        let hashes = 0;
        while (text[j + hashes] === '#') hashes++;
        if (text[j + hashes] === '"') {
          const close = '"' + '#'.repeat(hashes);
          const start = j + hashes + 1;
          const end = text.indexOf(close, start);
          const stop = end < 0 ? n : end;
          strings.push({ text: text.slice(start, stop), line: lineAt(text, i) });
          blanks.push([i, Math.min(stop + close.length, n)]);
          i = stop + close.length;
          continue;
        }
        i = j; // a raw identifier such as r#type
      } else if (['b', 'c'].includes(word) && text[j] === '"') {
        i = j; // the string itself is read next time round
      } else if (word === 'b' && text[j] === "'") {
        i = j; // a byte, read as a char literal next time round
      } else {
        i = j;
      }
    } else if (c === '"') {
      let k = i + 1;
      while (k < n && text[k] !== '"') k += text[k] === '\\' ? 2 : 1;
      strings.push({ text: text.slice(i + 1, Math.min(k, n)), line: lineAt(text, i) });
      blanks.push([i, Math.min(k + 1, n)]);
      i = k + 1;
    } else if (c === "'") {
      if (text[i + 1] === '\\') {
        let k = i + 3;
        while (k < n && text[k] !== "'") k++;
        blanks.push([i, Math.min(k + 1, n)]);
        i = k + 1;
      } else {
        const width = text.codePointAt(i + 1) > 0xffff ? 2 : 1;
        if (text[i + 1 + width] === "'") {
          blanks.push([i, i + width + 2]); // a char literal
          i += width + 2;
        } else {
          i += 1; // a lifetime's mark
        }
      }
    } else {
      i++;
    }
  }
  return { strings, blanks };
}

/**
 * Every attribute, #[...] or #![...], with its content and line. Its start and its closing bracket
 * are found on the code (rustCode), so a bracket inside a string, a char or a comment neither
 * starts nor ends one; its content is then taken from the raw text, strings and all (stage 3 step
 * 1's review, finding 11). An attribute written in a comment is read too, as text within that
 * comment, as before: it only over-reports.
 */
function attributes(text) {
  const out = [];
  const code = rustCode(text);
  for (const match of code.matchAll(/#!?\s*\[/g)) out.push(attributeAt(text, code, match.index, match[0].length, code.length));
  for (const [start, end] of lexRust(text).blanks) {
    if (text[start] !== '/') continue; // a string or a char literal: never an attribute
    for (const match of text.slice(start, end).matchAll(/#!?\s*\[/g)) {
      out.push(attributeAt(text, text, start + match.index, match[0].length, end));
    }
  }
  return out;
}

/** The attribute whose opening, `open` characters long, is at `at`, closed at its matching bracket as `seen` shows it, before `stop`. */
function attributeAt(text, seen, at, open, stop) {
  let depth = 1;
  let k = at + open;
  while (k < stop && depth > 0) {
    if (seen[k] === '[') depth++;
    else if (seen[k] === ']') depth--;
    k++;
  }
  return { content: text.slice(at + open, k - 1), whole: text.slice(at, k), line: lineAt(text, at) };
}

/** The first line of code: not blank and not a line comment. */
const firstCode = (text) => text.split('\n').map((line) => line.trim()).find((line) => line !== '' && !line.startsWith('//')) ?? '';

/**
 * The windows library's parts that only the inject feature may switch on: the real sink's two, and
 * from full access, build step 2, Part E, the system part's four (its plan, "Read for this plan"):
 * the service calls, the job calls, CreateEnvironmentBlock, and GetSecurityInfo with the text forms
 * of an access list and an account id. Step 2's security review added the compositor's part, for
 * the ask window's read of whether a window above it is cloaked (DwmGetWindowAttribute).
 */
export const INJECT_PARTS = [
  'windows/Win32_UI_Input_KeyboardAndMouse', 'windows/Win32_System_Shutdown', 'windows/Win32_System_Services',
  'windows/Win32_System_JobObjects', 'windows/Win32_System_Environment', 'windows/Win32_Security_Authorization',
  'windows/Win32_Graphics_Dwm',
];

/**
 * The windows library's parts every build switches on today, as Cargo.toml lists them. A part not
 * here is a reason, until a review adds it: Win32_UI_Accessibility, say, would let COM drive other
 * programs' controls, and Win32_System_Memory would give VirtualProtect. Added at the review.
 * Proof 4 added Win32_System_StationsAndDesktops, as the design's "Dependencies and licences"
 * gives it: which desktop takes input (OpenInputDesktop, GetUserObjectInformationW, CloseDesktop),
 * read only. Stage 2's build step 2 added Win32_System_Time for the tray's "Phone in control since
 * 14:02" in the PC's local time (FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime), read only:
 * the part's calls that change the time zone are never names (TIME_ACTS). Full access, build step
 * 2, Part E took Win32_System_Registry out with the start-up entry: no build reads or writes the
 * registry (REGISTRY_WORDS).
 */
export const WINDOWS_PARTS = [
  'Win32_Foundation', 'Win32_Graphics_Direct2D', 'Win32_Graphics_Direct2D_Common', 'Win32_Graphics_Direct3D',
  'Win32_Graphics_Direct3D11', 'Win32_Graphics_DirectWrite', 'Win32_Graphics_Dxgi', 'Win32_Graphics_Dxgi_Common',
  'Win32_Graphics_Gdi', 'Win32_NetworkManagement_IpHelper', 'Win32_NetworkManagement_Ndis', 'Win32_Networking_WinHttp',
  'Win32_Networking_WinSock', 'Win32_Security', 'Win32_Security_Cryptography', 'Win32_System_LibraryLoader',
  'Win32_System_Performance', 'Win32_System_Power', 'Win32_System_RemoteDesktop',
  'Win32_System_StationsAndDesktops', 'Win32_System_Threading', 'Win32_System_Time', 'Win32_UI_HiDpi', 'Win32_UI_Shell',
  'Win32_UI_WindowsAndMessaging',
];

/**
 * The registry, which no helper reads or writes since Part E: a call's name (advapi32's Reg...
 * calls), the windows library's part and its key handles, found as words in the source.
 */
export const REGISTRY_WORDS = /\bReg[A-Z]\w*|\bRegistry\b|\bHKEY_\w*/g;
/** An imported name of the registry's calls: refused in the development and the installed build. */
export const REGISTRY_IMPORT = /^Reg[A-Z]/;
/** The registry's calls the start-up entry used, and their kin, looked for in the bytes too. */
export const REGISTRY_CALLS = [
  'RegGetValueW', 'RegSetKeyValueW', 'RegDeleteKeyValueW', 'RegSetValueExW', 'RegCreateKeyExW', 'RegOpenKeyExW',
  'RegQueryValueExW', 'RegDeleteValueW',
];

/** The version file's folder and its one file. Part T compiles it with the MinGW folder's windres. */
export const RES_FILE = 'res/version.rc';

/**
 * The version file's words, for Cargo.toml's version `a.b.c`: one version block with the numbers,
 * the product and file description "RigWake Screen", and nothing else. A whole-line `//` comment is
 * passed over; every other line must give these words, in this order.
 */
export function versionWords(version) {
  const [a, b, c] = version.split('.');
  const numbers = `${a},${b},${c},0`;
  const text = [
    '1 VERSIONINFO', `FILEVERSION ${numbers}`, `PRODUCTVERSION ${numbers}`, 'FILEOS 0x40004', 'FILETYPE 0x1', 'BEGIN',
    'BLOCK "StringFileInfo"', 'BEGIN', 'BLOCK "040904B0"', 'BEGIN',
    'VALUE "FileDescription", "RigWake Screen"', `VALUE "FileVersion", "${version}"`,
    'VALUE "ProductName", "RigWake Screen"', `VALUE "ProductVersion", "${version}"`,
    'END', 'END', 'BLOCK "VarFileInfo"', 'BEGIN', 'VALUE "Translation", 0x409, 1200', 'END', 'END',
  ].join('\n');
  return rcWords(text);
}

/** The words of a version file: a quoted text, a comma, or a run of anything else but space. */
const rcWords = (text) => text.match(/"[^"\n]*"|,|"|[^\s,"]+/g) ?? [];

/** Cargo.toml's [package] version, three numbers, or null. */
export function packageVersion(toml) {
  let table = '';
  for (const line of String(toml).split(/\r?\n/)) {
    const head = line.match(/^\s*\[([^\]]*)\]\s*(?:#.*)?$/);
    if (head) {
      table = head[1].trim();
      continue;
    }
    const version = line.match(/^\s*version\s*=\s*"(\d+\.\d+\.\d+)"\s*(?:#.*)?$/);
    if (table === 'package' && version) return version[1];
  }
  return null;
}

/** The rules for res/: the version file alone, its words exactly Cargo.toml's version's. */
function resRules(files, dirs, top) {
  const reasons = [];
  const inRes = [...files.keys()].filter((path) => path.toLowerCase().startsWith('res/'));
  for (const path of inRes.filter((p) => p !== RES_FILE)) reasons.push(`${path}: res/ holds only ${RES_FILE}`);
  for (const dir of [...dirs].filter((d) => d.toLowerCase().startsWith('res/'))) reasons.push(`${dir}: res/ holds no folder`);
  if (!top.has('res') || !files.has(RES_FILE)) {
    reasons.push(`${RES_FILE} is missing: the installed build's name and version come from it (Part T)`);
    return reasons;
  }
  const text = files.get(RES_FILE);
  const version = packageVersion(files.get('Cargo.toml') ?? '');
  if (!version) reasons.push(`Cargo.toml has no [package] version of three numbers for ${RES_FILE} to give`);
  const lines = text.split(/\r?\n/);
  const kept = [];
  lines.forEach((line, index) => {
    if (/^\s*\/\//.test(line)) return; // a whole-line comment
    const where = `${RES_FILE}:${index + 1}`;
    if (/[#\\]|\/\*|\*\/|\/\//.test(line)) reasons.push(`${where} has a #, a backslash or a comment after words: the version file holds its words alone`);
    kept.push(line);
  });
  if (version) {
    const words = rcWords(kept.join('\n'));
    const expected = versionWords(version);
    const same = words.length === expected.length && words.every((word, i) => word === expected[i]);
    if (!same) {
      reasons.push(`${RES_FILE} must be one version block with ${version}'s numbers, "RigWake Screen" as the product and file description, and nothing else`);
    }
  }
  return reasons;
}

/**
 * The windows library's parts the system proof's Cargo.toml may switch on: the service calls, the
 * token calls, the start of a program and the threads, the session at the PC's screen, the
 * desktops, the stop keys and the message loop they need. Part B fixes the list at the first
 * compile, from what the program really needs.
 */
export const PROOF_WINDOWS_PARTS = [
  'Win32_Foundation', 'Win32_Security', 'Win32_System_Services', 'Win32_System_Threading', 'Win32_System_RemoteDesktop',
  'Win32_System_StationsAndDesktops', 'Win32_UI_Input_KeyboardAndMouse', 'Win32_UI_WindowsAndMessaging',
];
/** The system proof's two libraries, and the one way it takes the helper's: by path, no feature. */
const PROOF_LIBRARIES = ['rigwake-screen', 'windows'];
const PROOF_HELPER_PATH = '../..';
/** The tables and the [package] keys the proof's Cargo.toml may have. */
const PROOF_TABLES = ['package', 'dependencies'];
const PROOF_PACKAGE_KEYS = ['name', 'version', 'edition', 'rust-version', 'description', 'publish', 'license'];
const PROOF_PACKAGE_NAME = 'rigwake-system-proof';

/** The helper's libraries, by their names in Cargo.toml. Stage 2 adds none. */
export const LIBRARIES = ['miniz_oxide', 'serde_json', 'str0m', 'windows'];

/** The other texts [dependencies] may hold: str0m's one feature. A version is a number. */
const LIBRARY_TEXTS = ['wincrypto'];
/** The tables Cargo.toml may have. Another can move what cargo builds or where it comes from. */
const MANIFEST_TABLES = ['package', 'features', 'dependencies'];

/**
 * The compile_error! guards, each with its cfg exactly as the design gives it. The third, for a
 * doc example, was added at the review: rustdoc sets cfg(doctest) while it gathers the examples,
 * and builds them against the library as it is built normally, so the test guard can't stop one.
 */
const GUARD_DEV = /^#\[\s*cfg\s*\(\s*all\s*\(\s*feature\s*=\s*"dev"\s*,\s*feature\s*=\s*"inject"\s*\)\s*\)\s*\]\s*compile_error!\s*\(\s*"(?:[^"\\]|\\.)*"\s*\)\s*;/;
const GUARD_TEST = /^#\[\s*cfg\s*\(\s*all\s*\(\s*test\s*,\s*feature\s*=\s*"inject"\s*\)\s*\)\s*\]\s*compile_error!\s*\(\s*"(?:[^"\\]|\\.)*"\s*\)\s*;/;
const GUARD_DOCTEST = /^#\[\s*cfg\s*\(\s*all\s*\(\s*doctest\s*,\s*feature\s*=\s*"inject"\s*\)\s*\)\s*\]\s*compile_error!\s*\(\s*"(?:[^"\\]|\\.)*"\s*\)\s*;/;
const LIB_GUARDS = { dev: GUARD_DEV, test: GUARD_TEST, doctest: GUARD_DOCTEST };

/** `text` with its leading blank lines, line comments and inner attributes (#![...]) taken off. */
function afterPreamble(text) {
  let rest = text;
  for (;;) {
    rest = rest.replace(/^\s+/, '');
    if (rest.startsWith('//')) {
      const end = rest.indexOf('\n');
      rest = end < 0 ? '' : rest.slice(end + 1);
    } else if (rest.startsWith('#![')) {
      let depth = 0;
      let k = 2;
      do {
        if (rest[k] === '[') depth++;
        else if (rest[k] === ']') depth--;
        k++;
      } while (k < rest.length && depth > 0);
      rest = rest.slice(k);
    } else {
      return rest;
    }
  }
}

/**
 * Cargo.toml read line by line, as far as the scan needs. For each line: `code`, the line with its
 * comment taken off and each string written as "S", but a string that is a key (before = or .) as
 * its plain text; `all`, the same with every string as its plain text; and its strings, each
 * marked key or value. A string the line does not close (a multi-line one) is marked `unclosed`.
 * No escape is allowed in the file, so a string is the plain text between its quotes.
 */
function manifestLines(toml) {
  return toml.split(/\r?\n/).map((raw, index) => {
    let code = '';
    let all = '';
    const strings = [];
    let open = null;
    let text = '';
    for (let i = 0; i < raw.length; i++) {
      const c = raw[i];
      if (open) {
        if (c !== open) {
          text += c;
          continue;
        }
        const next = raw.slice(i + 1).trimStart()[0];
        const key = next === '=' || next === '.';
        strings.push({ text, key });
        code += key ? text : '"S"';
        all += text;
        open = null;
        text = '';
      } else if (c === '#') {
        break;
      } else if (c === '"' || c === "'") {
        open = c;
      } else {
        code += c;
        all += c;
      }
    }
    return { line: index + 1, code, all, strings, unclosed: open !== null };
  });
}

/**
 * Cargo.toml's reasons. The design's rule: the inject feature exactly as it gives it. Added at the
 * review: no other feature and no default; the inject parts switched on nowhere else; only the
 * tables [package], [features] and [dependencies], and no key before them; no path, workspace or
 * build key anywhere; only today's libraries, with only today's windows parts and str0m's one
 * feature; and no backslash or multi-line string, which could hide a name from this reading.
 */
function manifestRules(toml) {
  const reasons = [];
  const where = (line) => `Cargo.toml:${line}`;
  for (const m of toml.matchAll(/\\/g)) {
    reasons.push(`${where(lineAt(toml, m.index))} holds a backslash: an escape could hide a name from the scan, and Cargo.toml needs none`);
  }
  const KEY_WHY = {
    path: 'it points cargo at code outside the folders the scan reads',
    workspace: 'it joins a workspace, whose settings the scan does not read',
    build: 'a build script, which cargo runs at every build',
  };
  const tables = new Set();
  const entries = [];
  let table = null;
  for (const { line, code, all, strings, unclosed } of manifestLines(toml)) {
    if (unclosed) reasons.push(`${where(line)} holds a string that does not end on its line (a multi-line string), which the scan can't read`);
    if (/^\s*\[/.test(all)) {
      const head = all.trim().replace(/\s+/g, '');
      if (head.startsWith('[[')) {
        reasons.push(`${where(line)} has a ${head} table: it names a target, which builds a program the fence does not read`);
        table = head;
      } else {
        table = head.replace(/^\[|\]$/g, '');
        if (!MANIFEST_TABLES.includes(table)) {
          reasons.push(`${where(line)} has a [${table}] table: only [package], [features] and [dependencies] may be there, since another table can move what cargo builds or where it comes from`);
        }
      }
      tables.add(table);
      continue;
    }
    for (const m of code.matchAll(/(?:^|[\s{,.])(path|workspace|build)\s*=/g)) reasons.push(`${where(line)} sets ${m[1]}: ${KEY_WHY[m[1]]}`);
    const values = strings.filter((s) => !s.key).map((s) => s.text);
    const eq = code.indexOf('=');
    if (eq >= 0) {
      const key = code.slice(0, eq).replace(/\s+/g, '');
      if (table === null) reasons.push(`${where(line)} sets ${key} before any table: a key there can make a table the scan refuses, such as [lib] or [workspace]`);
      entries.push({ table, key, line, values });
    } else if (entries.length > 0) {
      entries[entries.length - 1].values.push(...values); // the next lines of a list
    }
  }

  if (!tables.has('features')) {
    reasons.push('Cargo.toml has no [features] table, so no inject feature');
  } else {
    const features = entries.filter((entry) => entry.table === 'features');
    for (const { key } of features.filter((entry) => entry.key !== 'dev' && entry.key !== 'inject')) {
      reasons.push(`Cargo.toml's features hold "${key}", which the design does not: only dev and inject${key === 'default' ? ' (a default feature is on in every build)' : ''}`);
    }
    const named = (key) => features.filter((entry) => entry.key === key);
    const dev = named('dev');
    if (dev.length !== 1 || dev[0].values.length !== 0) reasons.push('Cargo.toml\'s dev feature must be there and empty: dev = []');
    const inject = named('inject');
    const parts = inject.flatMap((entry) => entry.values);
    if (inject.length === 0) reasons.push('Cargo.toml has no inject feature');
    else if (inject.length > 1 || parts.length !== INJECT_PARTS.length || !INJECT_PARTS.every((part) => parts.includes(part))) {
      reasons.push(`Cargo.toml's inject feature must be exactly ${INJECT_PARTS.join(', ')}`);
    }
  }
  const injectParts = INJECT_PARTS.map((part) => part.replace('windows/', ''));
  for (const entry of entries.filter((e) => e.table !== 'features')) {
    for (const value of entry.values) {
      const part = injectParts.find((p) => value.includes(p));
      if (part) reasons.push(`Cargo.toml switches on ${part} for every build: only the inject feature may`);
    }
  }
  for (const entry of entries.filter((e) => e.table === 'dependencies')) {
    const library = entry.key.split('.')[0];
    if (!LIBRARIES.includes(library)) reasons.push(`${where(entry.line)} adds the library ${library}: stage 2 adds none, and a new one needs the owner's OK and a place in the fence's list`);
    for (const value of entry.values) {
      if (/^[0-9][0-9.]*$/.test(value) || LIBRARY_TEXTS.includes(value) || WINDOWS_PARTS.includes(value)) continue;
      if (injectParts.some((p) => value.includes(p))) continue; // reported above
      reasons.push(`${where(entry.line)} holds "${value}" in [dependencies], which the fence does not know: a new windows part, library feature or source is cleared by a review and added to the fence's lists first`);
    }
  }
  return reasons;
}

/**
 * The system proof's Cargo.toml reasons, from the plan's Part A: only [package] and
 * [dependencies], and no key before them; in [package] only a few plain keys, and its name is
 * the program the fence reads; only the libraries windows and rigwake-screen, each once; the
 * helper's library only as { path = "../.." }, so no feature of it; windows only with a version
 * and the parts in PROOF_WINDOWS_PARTS; and, as for the helper's, no backslash or multi-line
 * string. `path` is the file's path as the crate has it.
 */
function proofManifestRules(toml, path) {
  const reasons = [];
  const where = (line) => `${path}:${line}`;
  for (const m of toml.matchAll(/\\/g)) {
    reasons.push(`${where(lineAt(toml, m.index))} holds a backslash: an escape could hide a name from the scan, and Cargo.toml needs none`);
  }
  const entries = [];
  let table = null;
  for (const { line, code, all, strings, unclosed } of manifestLines(toml)) {
    if (unclosed) reasons.push(`${where(line)} holds a string that does not end on its line (a multi-line string), which the scan can't read`);
    if (/^\s*\[/.test(all)) {
      const head = all.trim().replace(/\s+/g, '');
      table = head.startsWith('[[') ? head : head.replace(/^\[|\]$/g, '');
      if (head.startsWith('[[')) reasons.push(`${where(line)} has a ${head} table: it names a target, which builds a program the fence does not read`);
      else if (!PROOF_TABLES.includes(table)) reasons.push(`${where(line)} has a [${table}] table: only [package] and [dependencies] may be there`);
      continue;
    }
    const values = strings.filter((s) => !s.key).map((s) => s.text);
    const eq = code.indexOf('=');
    if (eq >= 0) {
      const key = code.slice(0, eq).replace(/\s+/g, '');
      if (table === null) reasons.push(`${where(line)} sets ${key} before any table: a key there can make a table the scan refuses`);
      entries.push({ table, key, line, rest: code.slice(eq + 1), values });
    } else if (entries.length > 0) {
      const last = entries[entries.length - 1]; // the next lines of a list
      last.rest += code;
      last.values.push(...values);
    }
  }
  for (const entry of entries.filter((e) => e.table === 'package')) {
    if (!PROOF_PACKAGE_KEYS.includes(entry.key)) {
      reasons.push(`${where(entry.line)} sets ${entry.key} in [package]: only ${PROOF_PACKAGE_KEYS.join(', ')} may be there`);
    }
  }
  const name = entries.filter((e) => e.table === 'package' && e.key === 'name');
  if (name.length !== 1 || name[0].values.join() !== PROOF_PACKAGE_NAME) {
    reasons.push(`${path} must name its package ${PROOF_PACKAGE_NAME}, the program the fence reads`);
  }
  const dependencies = entries.filter((e) => e.table === 'dependencies');
  for (const library of PROOF_LIBRARIES) {
    if (dependencies.filter((e) => e.key === library).length !== 1) reasons.push(`${path} must name the library ${library} once in [dependencies]`);
  }
  for (const entry of dependencies) {
    const keys = [...entry.rest.matchAll(/([A-Za-z0-9_-]+)\s*=/g)].map((m) => m[1]);
    if (entry.key === 'rigwake-screen') {
      if (keys.join() !== 'path' || entry.values.join() !== PROOF_HELPER_PATH) {
        reasons.push(`${where(entry.line)} must take the helper's library as rigwake-screen = { path = "${PROOF_HELPER_PATH}" }: no other path, no feature, no other key`);
      }
    } else if (entry.key === 'windows') {
      for (const key of keys.filter((k) => k !== 'version' && k !== 'features')) {
        reasons.push(`${where(entry.line)} sets ${key} for windows: only its version and its parts`);
      }
      for (const value of entry.values) {
        if (/^[0-9][0-9.]*$/.test(value) || PROOF_WINDOWS_PARTS.includes(value)) continue;
        reasons.push(`${where(entry.line)} holds "${value}" for windows, which the fence does not know: the proof's parts are PROOF_WINDOWS_PARTS, and a version is a number`);
      }
    } else {
      reasons.push(`${where(entry.line)} sets ${entry.key} in [dependencies]: the system proof takes only ${PROOF_LIBRARIES.join(' and ')}`);
    }
  }
  return reasons;
}

/** The first fence's reasons in the source: the three guards in lib.rs and the one in main.rs. */
function guardRules(files) {
  const reasons = [];
  const lib = files.get('src/lib.rs');
  if (lib !== undefined) {
    let rest = afterPreamble(lib);
    const seen = new Set();
    for (;;) {
      const hit = Object.entries(LIB_GUARDS).map(([name, re]) => [name, rest.match(re)]).find(([, m]) => m);
      if (!hit) break;
      seen.add(hit[0]);
      rest = afterPreamble(rest.slice(hit[1][0].length));
    }
    if (seen.size !== Object.keys(LIB_GUARDS).length) {
      reasons.push('src/lib.rs must begin with the three compile_error! guards, before any item: #[cfg(all(feature = "dev", feature = "inject"))], #[cfg(all(test, feature = "inject"))] and #[cfg(all(doctest, feature = "inject"))]');
    }
  }
  const main = files.get('src/main.rs');
  if (main !== undefined && !GUARD_TEST.test(afterPreamble(main))) {
    reasons.push('src/main.rs must begin with the compile_error! guard #[cfg(all(test, feature = "inject"))], before any item');
  }
  return reasons;
}

const wordRe = (name) => new RegExp(`\\b${name}\\b`, 'g');
const escapeRe = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
/** Paths are judged in lower case: Windows, and so cargo, finds src/Input/Inject.rs as src/input/inject.rs. */
const isInjectOnly = (low) => INJECT_FILES.includes(low) || low.startsWith('src/local/') || low.startsWith('src/input/inject/');
const isStub = (low) => low.startsWith('proofs/av-stub/');
const isSystemProof = (low) => low.startsWith(PROOF_DIR);

/** Rules for Rust source in every file: ways to reach Windows, or to build code, that the scan can't follow. */
const RUST_BANNED = [
  [/\bextern\b(?!\s+crate\b)(?!\s*(?:"[^"\n]*"\s*)?fn\b)/g, 'has an extern that is not a function with a calling convention: an extern block declares Windows calls round the windows library'],
  [/\blink\s*!\s*[(\[{]/g, 'uses a link! macro, which declares a Windows call round the library\'s features'],
  [/\bcore\s*::\s*(?:link\b|\{[^}]*\blink\b)/g, 'names the windows library\'s link macro'],
  [/\blink\s+as\b/g, 'renames a link macro, which declares a Windows call round the library\'s features'],
  [/\bcore\s+as\b/g, 'renames windows::core, where the link macro lives'],
  [/\bwindows_(?:link|core|targets)\b/g, 'names the windows library\'s own crates, where the link macro lives'],
  [/\blink_(?:name|ordinal)\b/g, 'names a link attribute'],
  [/\blink_section\b/g, 'places data in a section of its choosing, such as the code section'],
  [/\b(?:asm|global_asm|naked_asm)\b/g, 'names inline assembly, which could call Windows with no import'],
  [/\barch\s*::/g, 'names core::arch or std::arch, where inline assembly lives'],
  [/\binclude\s*!|::\s*include\b|\binclude\s+as\b/g, 'includes code from another file, which the scan would not see in place'],
  [/```|~~~/g, 'holds a doc example fence: cargo builds doc examples against the library as it is built normally'],
  [/^[ \t]*\/\/[\/!](?: *\t| {4})/gm, 'has an indented line in a doc comment, which rustdoc builds as a doc example'],
  [/\/\*[*!]/g, 'has a block doc comment, which can hold a doc example'],
];

/** Rules for Rust source outside the loader: ways to turn an address or data into a call. */
const LOADER_ONLY = [
  [/\bextern\s*(?:"[^"\n]*"\s*)?fn\s*\(/g, 'has a function-pointer type with a calling convention'],
  [/\btransmute(?:_copy)?\b/g, 'transmutes, which can turn an address into a function to call'],
  [/\bas\s*\*\s*(?:const|mut)\s+(?:unsafe\s+)?(?:extern\s*(?:"[^"\n]*"\s*)?)?fn\b/g, 'casts a pointer to a function type, which can call any address'],
  [/\bunion\s+[A-Za-z_]\w*\s*(?:[<{]|where\b)/g, 'defines a union, which can turn data into a function to call'],
];

/**
 * Scans a crate read by readCrate (or made up in the same shape) and returns { pass, reasons }.
 * The rules, from the design's "Two fences", with each one that goes past it marked "added":
 * - the first fence in place: Cargo.toml's inject feature exactly as the design gives it, and the
 *   compile_error! guards at the top of lib.rs and main.rs. Added: the third guard, for doc
 *   examples, and every rule of manifestRules above;
 * - the real only names only in the three inject-only files, each behind inject (as is every file
 *   under local/, and added: under input/inject/);
 * - no never name anywhere, in src/ or proofs/ (added: or layout/, the C probe);
 * - PostMessageW only in tray.rs and under local/;
 * - GetProcAddress and LoadLibrary only in video/nvenc_sys.rs;
 * - added at proof 4's review: the target check's reads of real windows (TARGET_READS) only in
 *   input/target.rs (added at Part G: OpenProcessToken in TOKEN_FILE too, TOKEN_READS; at step 3's
 *   Part A: the three of DESK_READS in DESK_FILE too);
 * - no extern block, #[link], link_name or link! anywhere, and no function-pointer type with a
 *   calling convention outside video/nvenc_sys.rs. Added: RUST_BANNED and LOADER_ONLY above, so
 *   no other name for the link macro, no inline assembly, no included code, and no way to turn an
 *   address or data into a call outside that file;
 * - no test in the inject-only files or in proofs/av-stub; no doc example. Added: in any file, in
 *   any form (fenced, indented or in a block comment), and no doc comment at all in the
 *   inject-only files and the av-stub;
 * - no tests/ folder. Added: only today's names at the crate's top level, in any case, no src/bin/,
 *   and no cargo setting or toolchain file in the crate or any folder above it;
 * - added: only one file starts another program (tray.rs until Part D, now STARTER_FILE), and
 *   nothing names UI Automation or MSAA;
 * - a test command text only ever as a whole string of its own;
 * - from the full access plan's Part A, the system proof (PROOF_DIR): under proofs/ only it and
 *   the unbuilt av-stub; in its folder only PROOF_TOP, and no src/bin; its own names (PROOF_ONLY),
 *   CreateProcessAsUserW and the reads in PROOF_READS only in its win.rs; SendInput,
 *   LockWorkStation, SYSTEM_NEVER and any window call nowhere in it; no test and no doc comment;
 *   its Cargo.toml by proofManifestRules. Its Cargo.toml and Cargo.lock are read for names only, not
 *   by Rust's rules. Outside the proof each PROOF_ONLY name is refused but in its one file under
 *   local/ (INSTALLED_ONLY) and RegisterHotKey, whose real sink rule stays.
 * - added at the review of Proof S: TOKEN_RIGHTS_NEVER in no file at all.
 * - added at full access, build step 1, Part D: only STARTER_FILE starts a program, by
 *   starterRules; only PIPE_FILE makes a pipe, with std::io::pipe(); PIPE_NEVER and the named
 *   pipes' folder in no file under src/.
 * - added at full access, build step 2, Part A: SYSTEM_NEVER in every file; each INSTALLED_ONLY
 *   name only in its one file under local/ (CreateProcessAsUserW so in REAL_STARTER_FILE);
 *   TokenLinkedToken in TOKEN_FILE only, and under src/ every ACCESS_WORDS word and any access
 *   mask made from a number too; WAKE_EVENT in WAKE_FILE only; open_folder only in
 *   OPEN_FOLDER_FILES; in the starter every Command word its import or a start, explorer and own
 *   named twice each, and both starts exactly as STARTS; under src/ the word pipe in code only as
 *   the crate's own module (test modules included since Part B).
 * - added at full access, build step 2, Part J: each INSTALLED_SHARED name (SetEvent) only in its
 *   two files under local/.
 * - added at step 2's security review, finding 6: each INSTALLED_EXTRA name only in its files, and
 *   in the system proof's win.rs the two of PROOF_KEEPS.
 * - added at full access, build step 3, Part A: OpenDesktopW and SetThreadDesktop only in DESK_FILE
 *   (by INSTALLED_ONLY), which may also name the reads of DESK_READS; under src/ every
 *   DESK_ACCESS_WORDS word, and a desktop's mask made from a number other than 0, in DESK_FILE only.
 * - added at step 3's security review, S2: in DESK_FILE and TARGET_FILE the rights a desktop is
 *   opened with and each open call exactly as DESK_PINS writes them, each once.
 * - added at stage 3, build step 1, Part A: each of AWAY_FILES behind dev (AWAY_GATE); the
 *   FORWARD_PINS as text in FORWARD_FILE only, in every file read; GATE_FILE by gateRules, and no
 *   folder beside it for its modules.
 * - added at stage 3, build step 2, Part A: each of AWAY_TEXT_PINS in its file only, and the site's
 *   host (read from SITE_SOURCE by readCrate, as `site`) in SITE_FILE only, each in any case in
 *   every file read. A crate with no host read has no host rule; the command line then fails.
 * - added with the Timer: SetSuspendState in POWER_FILE only, not in the real sink's other files, and
 *   there only as SetSuspendState(0, 0, 0);
 *   SetWaitableTimer in POWER_FILE and the video thread's file only, there with its resume flag false.
 */
export function scanCrate(crate) {
  return scanRules(crate);
}

/**
 * The starter's own rules (Part D): every start is `Command::new(explorer)` or `Command::new(own)`,
 * at most one of each; `explorer` is bound once, to Windows' own explorer.exe, and `own` once, to
 * the program's own path; and no other way to start a program is named there.
 */
function starterRules(path, text, at) {
  const reasons = [];
  const why = 'the starter starts only Explorer for a folder and the program itself for a part';
  for (const m of text.matchAll(/\b(?:CreateProcess\w*|ShellExecute\w*|WinExec)\b/g)) {
    reasons.push(`${at(path, text, m.index)} names ${m[0]}: ${why}, each with Command`);
  }
  const counts = { explorer: 0, own: 0 };
  for (const m of text.matchAll(/\bCommand::new\s*\(([^)]*)\)/g)) {
    const target = m[1].trim();
    if (Object.hasOwn(counts, target)) counts[target] += 1;
    else reasons.push(`${at(path, text, m.index)} starts ${target || 'nothing named'}: ${why} (Command::new(explorer) or Command::new(own))`);
  }
  for (const [name, count] of Object.entries(counts)) {
    if (count > 1) reasons.push(`${path} starts ${name} ${count} times: ${why}, each once`);
  }
  const bindings = {
    explorer: /\blet\s+explorer\s*=\s*Path::new\(\s*&windows\s*\)\.join\(\s*"explorer\.exe"\s*\)\s*;/g,
    own: /\blet\s+own\s*=\s*std::env::current_exe\(\)\s*\?\s*;/g,
  };
  for (const [name, re] of Object.entries(bindings)) {
    const all = [...text.matchAll(new RegExp(`\\blet\\s+(?:mut\\s+)?${name}\\b`, 'g'))].length;
    const right = [...text.matchAll(re)].length;
    if (counts[name] > 0 && (right !== 1 || all !== 1)) {
      reasons.push(`${path} binds ${name} ${all} times, ${right} of them as the fence knows it: ${name === 'explorer' ? 'Windows\' own explorer.exe' : 'std::env::current_exe()'}, once`);
    }
  }

  // Added at step 2's Part A, from step 1's review, read in code only (comments and strings
  // blanked): every Command word is its import from std::process, not renamed, or one of the two
  // starts; each of explorer and own is named twice, where it is bound and in its start; and each
  // start's arguments are exactly as STARTS pins them.
  const code = rustCode(text);
  const imports = [...code.matchAll(/\buse\s+std\s*::\s*process\s*::\s*(?:Command|\{[^}]*\})\s*;/g)].map((m) => [m.index, m.index + m[0].length]);
  for (const m of code.matchAll(/\bCommand\b/g)) {
    const after = code.slice(m.index + m[0].length);
    const imported = imports.some(([from, to]) => m.index >= from && m.index < to) && !/^\s+as\b/.test(after);
    if (!imported && !/^\s*::\s*new\s*\(/.test(after)) {
      reasons.push(`${at(path, text, m.index)} names Command other than in its import from std::process or one of its two starts: ${why}, and Command is not renamed or handed on`);
    }
  }
  for (const name of Object.keys(counts)) {
    const words = [...code.matchAll(new RegExp(`\\b${name}\\b`, 'g'))].length;
    if (words !== 2 * Math.min(counts[name], 1)) {
      reasons.push(`${path} names ${name} ${words} times in code: ${counts[name] > 0 ? 'twice, where it is bound and in its start' : 'not at all, as it is not started'}`);
    }
  }
  for (const m of code.matchAll(/\bCommand\s*::\s*new\s*\(\s*(explorer|own)\s*\)/g)) {
    const rest = code.slice(m.index);
    const spawn = rest.match(/\.\s*spawn\s*\(\s*\)/);
    const chain = spawn ? rest.slice(0, spawn.index + spawn[0].length).replace(/\s+/g, '') : '';
    if (chain !== STARTS[m[1]]) {
      reasons.push(`${at(path, text, m.index)} starts ${m[1]} with other arguments than the fence pins: ${STARTS[m[1]]}`);
    }
  }
  return reasons;
}

/** Rust source with its comments blanked and its strings kept, all at the same places. */
function withoutComments(text) {
  const plain = text.split('');
  for (const [start, end] of lexRust(text).blanks) {
    if (/^\/[/*]/.test(text.slice(start, start + 2))) for (let i = start; i < end; i++) if (plain[i] !== '\n') plain[i] = ' ';
  }
  return plain.join('');
}

/** What a desktop is opened with, in the two files that open one: DESK_PINS. */
function deskPinRules(path, text, { names, texts }, at) {
  const reasons = [];
  // A desktop's name is a string, so strings are kept; the names are looked for in code alone. All
  // three stand at the same places.
  const kept = withoutComments(text);
  const code = rustCode(text);
  const spans = (from, re) => [...from.matchAll(re)].map((m) => [m.index, m.index + m[0].length]);
  const inside = (list, index) => list.some(([from, to]) => index >= from && index < to);
  const imports = spans(code, /\buse\s[^;]*;/g);
  const found = texts.map((pin) => spans(kept, new RegExp(`(?<![A-Za-z0-9_])${pin.split(' ').map(escapeRe).join('\\s+')}`, 'g')));
  let named = false;
  for (const name of names) {
    for (const m of code.matchAll(wordRe(name))) {
      if (inside(imports, m.index)) {
        if (/^\s+as\b/.test(code.slice(m.index + name.length))) reasons.push(`${at(path, text, m.index)} gives ${name} another name: what a desktop is opened with is pinned by its own`);
        continue;
      }
      named = true;
      if (!found.some((list) => inside(list, m.index))) {
        reasons.push(`${at(path, text, m.index)} names ${name} other than as the fence pins it: a desktop is opened only with the rights, the flags and the name written there (DESK_PINS)`);
      }
    }
  }
  if (named) {
    texts.forEach((pin, i) => {
      if (found[i].length !== 1) reasons.push(`${path} holds ${found[i].length} times, not once, what the fence pins: ${pin}`);
    });
  }
  return reasons;
}

/**
 * How SITE_FILE has the site's address (the open source plan's step 2), read in its code above its
 * test module, comments blanked and strings kept: each of SITE_PINS exactly once, SITE_TEXT named
 * as a constant twice (one for each build), no other read of a file into the program, and no read
 * of the build's environment.
 *
 * Step 2's review, finding 1: a pin counts only where it starts in code (one kept as a text is no
 * pin), every constant named SITE_TEXT stands inside one of the two pins, and the tests are a test
 * module that is the file's last item, so all above them is judged and nothing comes after.
 *
 * This pins where SITE_TEXT comes from. It does not follow what the code does with it: that the
 * installed program asks the site's own address is judged on the built program (judgeProgram).
 */
function sitePinRules(path, text, at) {
  const reasons = [];
  const plain = text.split('');
  for (const [start, end] of lexRust(text).blanks) {
    if (/^\/[/*]/.test(text.slice(start, start + 2))) for (let i = start; i < end; i++) if (plain[i] !== '\n') plain[i] = ' ';
  }
  const code = rustCode(text);
  const test = testPart(code);
  if (test && !test.last) {
    reasons.push(`${at(path, text, test.index)} starts its test part with other than a test module that is the file's last item: all above the tests is judged for the site's address, and nothing comes after them`);
  }
  const end = test ? test.index : code.length;
  const kept = plain.join('').slice(0, end);
  const above = code.slice(0, end);
  const pinned = [];
  for (const pin of SITE_PINS) {
    const found = [...kept.matchAll(new RegExp(`(?<![A-Za-z0-9_])${pin.split(' ').map(escapeRe).join('\\s*')}`, 'g'))]
      .filter((m) => above[m.index] === '#')
      .map((m) => [m.index, m.index + m[0].length]);
    if (found.length !== 1) reasons.push(`${path} holds ${found.length} times, not once, what the fence pins: ${pin}`);
    pinned.push(...found);
  }
  const names = [...above.matchAll(/\bconst\s+SITE_TEXT\b/g)];
  const named = names.length;
  if (named !== 2) reasons.push(`${path} names SITE_TEXT ${named} times in code above its tests, not twice: one for the installed build, one for every other`);
  for (const m of names) {
    if (!pinned.some(([from, to]) => m.index >= from && m.index < to)) {
      reasons.push(`${at(path, text, m.index)} names SITE_TEXT away from the two lines the fence pins: the site's address has those two and no other`);
    }
  }
  const reads = [...above.matchAll(/\b(include_str|include_bytes|include)\s*!/g)];
  for (const m of reads.slice(1)) {
    reasons.push(`${at(path, text, m.index)} reads a file into the program (${m[1]}): above its tests only the one read of ${SITE_NAME}`);
  }
  if (reads.length > 0 && reads[0][1] !== 'include_str') {
    reasons.push(`${at(path, text, reads[0].index)} reads a file into the program (${reads[0][1]}): above its tests only the one read of ${SITE_NAME}`);
  }
  for (const m of above.matchAll(/\b(option_env|env)\s*!/g)) {
    reasons.push(`${at(path, text, m.index)} reads the build's environment (${m[1]}): the site's address comes from its one file alone`);
  }
  return reasons;
}

/** The forbid line, spaces aside. */
const GATE_FORBID_RE = /#!\s*\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]/g;

/**
 * The gate's own rules (stage 3, build step 1, Part A). Its test module starts at the first
 * #[cfg(test)] in code, which must open a `mod` that is the file's last item; all above it is the
 * gate. There the forbid line stands in code, and no word of GATE_WORDS stands anywhere but in
 * that line, comments and strings included.
 */
/**
 * Stage 3, build step 2, Part C: AWAY_DEV_ONLY in one of AWAY_DEV_FILES. Each `#[cfg(feature =
 * "dev")]` and `#[cfg(not(feature = "dev"))]` above the test module (`any(...)` is not one: it is in
 * a program that runs) governs the item after it: up to its first `;` or `,` outside brackets, or
 * to the end of its first block, or to the end of the list it is in. If that item's code names a
 * word of the away path, it names a stand-in too, or it is a reason.
 */
function awayDevRules(path, text, at) {
  const reasons = [];
  const code = rustCode(text);
  const test = code.match(/#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*mod\s+tests\b/);
  const end = test ? test.index : code.length;
  const gate = /#\s*\[\s*cfg\s*\(\s*(?:not\s*\(\s*)?feature\s*=\s*"dev"\s*\)?\s*\)\s*\]/g;
  for (const m of text.matchAll(gate)) {
    if (m.index >= end || code[m.index] !== '#') continue;
    const item = itemAfter(code, m.index + m[0].length, end);
    const words = [...item.matchAll(AWAY_DEV_WORDS)].map((w) => w[0]);
    if (words.length === 0) continue;
    const named = new Set(item.match(/\b\w+\b/g) ?? []);
    if (AWAY_STAND_INS.some((word) => named.has(word))) continue;
    reasons.push(`${at(path, text, m.index)} is behind dev and names the away path (${words[0]}) with no stand-in: ${AWAY_DEV_ONLY}, so the tests run the code the installed build has`);
  }
  return reasons;
}

/**
 * The code of the item that starts at `from` (after any other attributes): to its first `;` or
 * `,` outside brackets, to the end of its first block, or to the bracket that ends the list it is
 * in; never past `end`.
 */
function itemAfter(code, from, end) {
  let depth = 0;
  let k = from;
  for (; k < end; k++) {
    const c = code[k];
    if (c === '(' || c === '[' || c === '{') depth++;
    else if (c === ')' || c === ']' || c === '}') {
      if (depth === 0) break;
      depth--;
      if (depth === 0 && c === '}') { k++; break; }
    } else if ((c === ';' || c === ',') && depth === 0) { k++; break; }
  }
  return code.slice(from, k);
}

/**
 * A file's test part, read in its code (comments and strings blanked): where the first
 * #[cfg(test)] stands, and whether it opens a `mod` that is the file's last item. Null with none.
 */
function testPart(code) {
  const test = code.match(/#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/);
  if (!test) return null;
  const from = test.index + test[0].length;
  const head = code.slice(from).match(/^\s*mod\s+[A-Za-z_]\w*\s*\{/);
  let last = false;
  if (head) {
    let depth = 0;
    let k = from + head[0].length - 1;
    for (; k < code.length; k++) {
      if (code[k] === '{') depth++;
      else if (code[k] === '}' && --depth === 0) break;
    }
    last = depth === 0 && code.slice(k + 1).trim() === '';
  }
  return { index: test.index, last };
}

function gateRules(path, text, at) {
  const reasons = [];
  const code = rustCode(text);
  const test = testPart(code);
  let end = text.length;
  if (test) {
    end = test.index;
    if (!test.last) {
      reasons.push(`${at(path, text, test.index)} starts its test part with other than a test module that is the file's last item: the gate's test module is its last item, so all above it is judged as the gate`);
    }
  }
  const above = text.slice(0, end);
  if (!new RegExp(GATE_FORBID_RE.source).test(rustCode(above))) {
    reasons.push(`${path} does not forbid unsafe code in code above its test module: the gate needs the line ${GATE_FORBID}`);
  }
  const judged = above.replace(GATE_FORBID_RE, (line) => line.replace(/[^\n]/g, ' '));
  for (const [word, re] of GATE_WORDS) {
    for (const m of judged.matchAll(re)) {
      reasons.push(`${at(path, text, m.index)} holds "${word}" above its test module: the gate has no unsafe code, can't panic and allocates nothing for a packet`);
    }
  }
  return reasons;
}

/** The scan's body: see scanCrate for its rules. */
function scanRules(crate) {
  if (!crate || !(crate.files instanceof Map)) return { pass: false, reasons: ['there is nothing to scan'] };
  const { files, top = new Set(), dirs = new Set(), configs = [], problems = [], site } = crate;
  const reasons = [...problems];
  const at = (path, text, index) => `${path}:${lineAt(text, index)}`;
  for (const path of ['Cargo.toml', 'src/lib.rs', 'src/main.rs']) {
    if (!files.has(path)) reasons.push(`${path} is missing: the scan can't judge the crate without it`);
  }
  for (const name of top) {
    if (!CRATE_TOP.includes(name)) {
      reasons.push(`the crate has ${name} at its top level: only ${CRATE_TOP.join(', ')} may be there. cargo builds or reads others (tests, examples, benches, build.rs, .cargo, a folder Cargo.toml points at), and rustup reads a toolchain file`);
    }
  }
  for (const path of configs) {
    reasons.push(`${path} changes how cargo or rustup builds the crate (its linker, a wrapper, the environment, the sources or the toolchain), and the scan does not judge it`);
  }
  if (files.has('Cargo.toml')) reasons.push(...manifestRules(files.get('Cargo.toml')));
  reasons.push(...guardRules(files));
  reasons.push(...resRules(files, dirs, top));

  const paths = [...files.keys(), ...dirs];
  for (const path of paths) {
    const parts = path.toLowerCase().split('/');
    if (parts.includes('.cargo') || parts.some((part) => part === 'rust-toolchain' || part === 'rust-toolchain.toml')) {
      reasons.push(`${path} is a cargo setting or toolchain file, which the scan does not judge`);
    }
    const low = parts.join('/');
    if (low === 'src/bin' || low.startsWith('src/bin/')) reasons.push(`${path} is under src/bin: cargo builds a program from it that the fence does not read`);
    for (const name of ['tests', 'examples', 'benches', 'build.rs']) {
      const stub = `proofs/av-stub/${name}`;
      if (low === stub || low.startsWith(`${stub}/`)) reasons.push(`${path}: the av-stub proof holds no test and no other program`);
    }
    if (parts[0] === 'proofs' && parts.length > 1 && !PROOFS.includes(parts[1])) {
      reasons.push(`${path} is under proofs/, which holds only system-proof and the unbuilt av-stub`);
    }
    if (isSystemProof(low) && parts.length > 2 && !PROOF_TOP.some((name) => name.toLowerCase() === parts[2])) {
      reasons.push(`${path}: the system proof's folder holds only ${PROOF_TOP.join(', ')}. cargo builds or reads others (tests, examples, benches, build.rs, .cargo), and rustup reads a toolchain file`);
    }
    if (low === `${PROOF_DIR}src/bin` || low.startsWith(`${PROOF_DIR}src/bin/`)) {
      reasons.push(`${path} is under the system proof's src/bin: cargo builds a program from it that the fence does not read`);
    }
    // Stage 3's Part A: a module of the gate's in a folder of its own would escape gateRules.
    const gateDir = GATE_FILE.replace(/\.rs$/, '');
    if (low === gateDir || low.startsWith(`${gateDir}/`)) reasons.push(`${path}: the gate is one file, ${GATE_FILE}, so no folder ${gateDir}/`);
  }
  for (const [path, text] of files) {
    if (path.toLowerCase() === `${PROOF_DIR}cargo.toml`) reasons.push(...proofManifestRules(text, path));
  }

  const code = [...files].filter(([path]) => /^(?:src|proofs|layout)\//i.test(path));
  for (const [path, text] of code) {
    const low = path.toLowerCase();
    const rust = !low.startsWith('layout/');
    const proof = isSystemProof(low);
    const proofWin = low === PROOF_WIN_FILE;
    const hits = (re, why, from = text) => {
      for (const m of from.matchAll(re)) reasons.push(`${at(path, text, m.index)} ${typeof why === 'function' ? why(m) : why}`);
    };
    // Names, in every file.
    if (!low.startsWith('proofs/') && !INJECT_FILES.includes(low)) {
      for (const name of REAL_ONLY) hits(wordRe(name), `names ${name}, which only the real sink's files may: ${INJECT_FILES.join(', ')}`);
    }
    // The Timer's: the sleep call in its one file, and no other file sets a timer that wakes the PC.
    if (INJECT_FILES.includes(low) && low !== POWER_FILE) hits(wordRe('SetSuspendState'), `names SetSuspendState, which only ${POWER_FILE} may`);
    if (low === POWER_FILE) {
      // In a `use` the call may only be named, under no other name. Anywhere else it is called, with
      // its three words 0: a sleep, not hibernate; nothing forced; the wake timer still wakes the PC.
      hits(
        /\bSetSuspendState(?:\s+as\b|(?<!^\s*use [^;]*)(?!\s*\(\s*0\s*,\s*0\s*,\s*0\s*\)))/gm,
        'names SetSuspendState other than as the fence pins it: SetSuspendState(0, 0, 0), under its own name',
        rustCode(text),
      );
      for (const name of REAL_ONLY.filter((n) => n !== 'SetSuspendState')) hits(wordRe(name), `names ${name}: the Timer's file sends no input and locks nothing`);
    }
    if (low === VIDEO_TIMER_FILE) {
      // In a `use` the call may only be named, under no other name. Anywhere else it is called with
      // its last word false, or is the name in the error's text. A comment is read as nothing.
      hits(
        /\bSetWaitableTimer(?:Ex\b|\s+as\b|(?<!^\s*use [^;]*)(?!\s*\([^()]*,\s*false\s*,?\s*\)|: \{e\}"))/gm,
        `sets a timer that may be a wake timer: only ${POWER_FILE} wakes the PC, so this one's last word is false`,
        withoutComments(text),
      );
    } else if (low.startsWith('src/') && low !== POWER_FILE) {
      hits(/\bSetWaitableTimer(?:Ex)?\b/g, `names SetWaitableTimer, which only ${POWER_FILE} and ${VIDEO_TIMER_FILE} may`);
    }
    if (proof) {
      for (const name of REAL_ONLY.filter((n) => !PROOF_ONLY.includes(n))) hits(wordRe(name), `names ${name}: the system proof sends no input and locks nothing`);
      for (const name of PROOF_NO_WINDOW) hits(wordRe(name), `names ${name}: the system proof has no window and posts no message`);
    }
    // Step 2's Part A: SYSTEM_NEVER in every file, not the proof's alone.
    for (const name of SYSTEM_NEVER) hits(wordRe(name), `names ${name}: it is on the system part's never list`);
    for (const name of TOKEN_RIGHTS_NEVER) hits(wordRe(name), `names ${name}, which switches a token's rights on: no file may`);
    // The proof's own names only in its win.rs. RegisterHotKey keeps its real sink rule above,
    // and in the proof is pinned to win.rs too. Those the installed build holds as well are pinned
    // by the rule below.
    if (!proofWin) {
      for (const name of PROOF_ONLY.filter((n) => (proof || !REAL_ONLY.includes(n)) && !INSTALLED_ONLY_NAMES.includes(n))) {
        hits(wordRe(name), `names ${name}, which only ${PROOF_WIN_FILE} may`);
      }
    }
    // Step 2's Part A: each installed-only name only in its one file under local/ (and the proof's
    // own names in its win.rs too).
    for (const [name, { file }] of Object.entries(INSTALLED_ONLY)) {
      if (low === file || (proofWin && PROOF_ONLY.includes(name))) continue;
      hits(wordRe(name), `names ${name}, which only ${file} may${PROOF_ONLY.includes(name) ? ` (and, in the system proof, ${PROOF_WIN_FILE})` : ''}`);
    }
    // Part J: each name two installed files share only in those two.
    for (const [name, { files: own }] of Object.entries(INSTALLED_SHARED)) {
      if (!own.includes(low)) hits(wordRe(name), `names ${name}, which only ${own.join(' and ')} may`);
    }
    // Step 2's security review, finding 6: each other installed-only name only in its files, and
    // the system proof's own two in its win.rs.
    for (const [name, { files: own }] of Object.entries(INSTALLED_EXTRA)) {
      if (own.includes(low) || (proofWin && PROOF_KEEPS.includes(name))) continue;
      hits(wordRe(name), `names ${name}, which only ${own.join(' and ')} may`);
    }
    // A token's linked token and every access word beyond the two read-only ones only in the token
    // file; the event's name only in the wake file.
    if (low !== TOKEN_FILE) {
      hits(wordRe(TOKEN_LINKED), `names ${TOKEN_LINKED}, a token's administrator half, which only ${TOKEN_FILE} may`);
      if (low.startsWith('src/')) {
        for (const word of ACCESS_WORDS) hits(wordRe(word), `names the access word ${word}, which only ${TOKEN_FILE} may: elsewhere only ${ACCESS_READS.join(' and ')}`);
        hits(ACCESS_MASK_MADE, `has an access mask made from a number, which only ${TOKEN_FILE} may`);
      }
    }
    // Step 3's Part A: every access word of a desktop beyond the read-only one only in the desktop file.
    if (low !== DESK_FILE && low.startsWith('src/')) {
      for (const word of DESK_ACCESS_WORDS) hits(wordRe(word), `names the access word ${word}, which only ${DESK_FILE} may: elsewhere a desktop is opened with no right or with ${DESK_ACCESS_READS.join(' and ')}`);
      hits(DESK_MASK_MADE, `has a desktop's access mask made from a number, which only ${DESK_FILE} may (DESKTOP_ACCESS_FLAGS(0), no right, is fine anywhere)`);
    }
    // Step 3's security review, S2: there, and in the target check, only as pinned.
    if (Object.hasOwn(DESK_PINS, low)) reasons.push(...deskPinRules(path, text, DESK_PINS[low], at));
    if (low !== WAKE_FILE) hits(wordRe(WAKE_EVENT), `names the wake event ${WAKE_EVENT}, which only ${WAKE_FILE} may`);
    // Part H: the stop thread has no window, and each registration and give-back names none.
    if (low === HOTKEY_FILE) {
      for (const name of HOTKEY_NO_WINDOW) hits(wordRe(name), `names ${name}: the stop thread has no window and posts no message`);
      const code = rustCode(text);
      // The window is the first argument of a registration and a give-back, and the second of a read.
      const noWindow = {
        RegisterHotKey: /^RegisterHotKey\s*\(\s*None\s*,/,
        UnregisterHotKey: /^UnregisterHotKey\s*\(\s*None\s*,/,
        PeekMessageW: /^PeekMessageW\s*\([^,()]*,\s*None\s*,/,
      };
      for (const m of code.matchAll(/\b(RegisterHotKey|UnregisterHotKey|PeekMessageW)\s*\(/g)) {
        if (!noWindow[m[1]].test(code.slice(m.index))) {
          reasons.push(`${at(path, text, m.index)} calls ${m[1]} with a window: the stop thread's calls name none (None)`);
        }
      }
    }
    if (low.startsWith('src/') && !OPEN_FOLDER_FILES.includes(low)) {
      hits(wordRe('open_folder'), `names open_folder, which only ${OPEN_FOLDER_FILES.join(', ')} may: only the face opens a folder`);
    }
    if (isInjectOnly(low) && firstCode(text).replace(/\s+/g, '') !== INJECT_GATE) {
      reasons.push(`${path} is not behind inject: its first line of code must be #![cfg(feature = "inject")]`);
    }
    // Stage 3's Part A, widened by step 2's Part C: the away path's two files are in the two
    // programs that run only, and the forwarded socket's exclusive bind and its socket call are
    // named in its file alone.
    if (AWAY_FILES.includes(low) && firstCode(text).replace(/\s+/g, '') !== AWAY_GATE) {
      reasons.push(`${path} is not behind dev or inject: its first line of code must be #![cfg(any(feature = "dev", feature = "inject"))], so a build with neither has no away path`);
    }
    if (rust && AWAY_DEV_FILES.includes(low)) reasons.push(...awayDevRules(path, text, at));
    if (low !== FORWARD_FILE) {
      for (const name of FORWARD_PINS) hits(new RegExp(escapeRe(name), 'g'), `names ${name}, which only ${FORWARD_FILE} may: the forwarded socket's own bind`);
    }
    // Stage 3, build step 2, Part A: the away code's file in store.rs alone, and the site's host in
    // signal/ask.rs alone, each in any case. The host's reason never names it.
    for (const [text, file] of Object.entries(AWAY_TEXT_PINS)) {
      if (low !== file) hits(new RegExp(escapeRe(text), 'gi'), `names ${text}, which only ${file} may`);
    }
    // The open source plan's step 2: the host itself in no file, and its file's name and its
    // stand-in in signal/ask.rs alone, where the address is read as the fence pins it.
    if (typeof site === 'string' && site !== '') {
      hits(new RegExp(escapeRe(site), 'gi'), `names the site's host, which no file may: the build reads it from ${SITE_NAME} beside the crate`);
    }
    if (low !== SITE_FILE) {
      hits(new RegExp(escapeRe(SITE_NAME), 'gi'), `names ${SITE_NAME}, which only ${SITE_FILE} may: the one place the site's address is read`);
      hits(new RegExp(escapeRe(SITE_STAND_IN), 'gi'), `names the stand-in for the site's address, which only ${SITE_FILE} may`);
    } else {
      reasons.push(...sitePinRules(path, text, at));
    }
    if (low === GATE_FILE) reasons.push(...gateRules(path, text, at));
    for (const name of [...NEVER_FUNCTIONS, ...NEVER_ADDED]) hits(wordRe(name), `names ${name}: it is on the never list`);
    for (const name of NEVER_TEXTS) hits(new RegExp(escapeRe(name), 'gi'), `names ${name}, ${NEVER_TEXT_WHY[name]}`);
    hits(NEVER_DLL_WORDS, (m) => `names the never DLL ${m[1]}`);
    hits(/uiautomation|iaccessible/gi, (m) => `names ${m[0]}: UI Automation and MSAA drive other programs' controls, through COM with no import`);
    if (low !== STARTER_FILE) {
      for (const m of text.matchAll(/\bCommand\b|\bCreateProcess\w*|\bShellExecute\w*|\bWinExec\b/g)) {
        if ((proofWin || low === REAL_STARTER_FILE) && m[0] === PROOF_START) continue;
        reasons.push(`${at(path, text, m.index)} names ${m[0]}, which starts another program: only ${STARTER_FILE} may (Explorer for a folder, the program itself for a part), ${PROOF_START} only in ${REAL_STARTER_FILE}, and in the system proof in ${PROOF_WIN_FILE}`);
      }
    } else {
      reasons.push(...starterRules(path, text, at));
    }
    // The pipe: made only in its file, and only by the standard library's call.
    if (low.startsWith('src/')) {
      if (low !== PIPE_FILE) {
        hits(/\bio::pipe\b|\bpipe\s*\(|\buse\s+std::io::\{[^}]*\bpipe\b/g, `makes a pipe, which only ${PIPE_FILE} may, with std::io::pipe()`);
        // Step 2's Part A, from step 1's review: in code, the word pipe is only the crate's own
        // module named by its path, so no alias of the standard library's call can pass. Test
        // modules too, since step 2's Part B.
        if (rust) {
          const code = rustCode(text);
          for (const m of code.matchAll(/\bpipe\b/g)) {
            const before = code.slice(Math.max(0, m.index - 64), m.index);
            const after = code.slice(m.index + m[0].length, m.index + m[0].length + 64);
            const modulePath = (/\bcrate\s*::\s*$/.test(before) && /^\s*(?:::|;)/.test(after))
              || (/\bmod\s+$/.test(before) && /^\s*;/.test(after))
              || (!/::\s*$/.test(before) && /^\s*::/.test(after));
            if (!modulePath) {
              reasons.push(`${at(path, text, m.index)} names pipe in code other than as the crate's own module (crate::pipe, mod pipe, pipe::): only ${PIPE_FILE} may, so no alias of std::io::pipe() is made elsewhere`);
            }
          }
        }
      }
      for (const name of PIPE_NEVER) hits(wordRe(name), `names ${name}: a named pipe, another pipe call or acting under another program's token, which no file under src/ may`);
      // \\.\pipe\ as Rust writes it, raw or with its backslashes escaped.
      hits(/\\+\.\\+pipe\\/gi, 'names the named pipes\' folder: no file under src/ may make or open a named pipe');
    }
    if (low !== 'src/tray.rs' && !low.startsWith('src/local/')) {
      hits(wordRe('PostMessageW'), 'names PostMessageW, which only tray.rs and the files under local/ may');
    }
    if (low !== LOADER_FILE) hits(/\b(GetProcAddress|LoadLibrary\w*)/g, (m) => `names ${m[1]}, which only ${LOADER_FILE} may`);
    if (low !== TARGET_FILE) {
      for (const name of TARGET_READS) {
        if (proofWin && PROOF_READS.includes(name)) continue;
        if (low === TOKEN_FILE && TOKEN_READS.includes(name)) continue;
        if (low === DESK_FILE && DESK_READS.includes(name)) continue;
        const also = [PROOF_READS.includes(name) ? PROOF_WIN_FILE : '', TOKEN_READS.includes(name) ? TOKEN_FILE : '',
          DESK_READS.includes(name) ? DESK_FILE : ''].filter(Boolean);
        hits(wordRe(name), `names ${name}, a read of real windows, which only ${TARGET_FILE} may${also.length ? ` (and ${also.join(' and ')})` : ''}`);
      }
    }
    // The proof's Cargo.toml and Cargo.lock are read for the names above only: Rust's rules make no
    // sense for them, and its Cargo.toml has rules of its own (proofManifestRules).
    if (PROOF_CARGO_FILES.includes(low)) continue;
    if (!rust) {
      hits(/\b(?:asm|__asm__|__asm)\b/g, 'names inline assembly, which could call Windows with no import');
      continue;
    }

    // Rust: ways to reach Windows or build code that the scan can't follow.
    for (const [re, why] of RUST_BANNED) hits(re, why);
    // Part E: no helper and no proof reads or writes the registry; the service starts with Windows.
    hits(REGISTRY_WORDS, (m) => `names ${m[0]}: no file reads or writes the registry, and the service starts with Windows`);
    if (low !== LOADER_FILE) for (const [re, why] of LOADER_ONLY) hits(re, `${why}: only ${LOADER_FILE} may`);
    if (isInjectOnly(low) || isStub(low) || proof) {
      hits(/^[ \t]*\/\/[\/!]|\/\*[*!]/gm, 'has a doc comment: the inject-only files and the proofs hold none, so no doc example of any form');
    }
    for (const attribute of attributes(text)) {
      const where = `${path}:${attribute.line}`;
      if (/\blink\s*\(/.test(attribute.content)) reasons.push(`${where} has a link attribute ${attribute.whole}`);
      if (/(?:^|[\s(,])path\s*=/.test(attribute.content)) reasons.push(`${where} points a module at another file: ${attribute.whole}`);
      if (/(?:^|[\s(,])doc\b/.test(attribute.content)) reasons.push(`${where} has a doc attribute ${attribute.whole}, which can hold a doc example`);
      if ((isInjectOnly(low) || isStub(low)) && /\btest\b/.test(attribute.content)) {
        reasons.push(`${where} has a test attribute ${attribute.whole}: no test program may hold the real sink`);
      }
      if (proof && /\btest\b/.test(attribute.content)) {
        reasons.push(`${where} has a test attribute ${attribute.whole}: the system proof holds no test, so no test program holds its calls`);
      }
    }
    if (low.startsWith('src/')) {
      for (const literal of rustStrings(text)) {
        for (const command of TEST_COMMAND_TEXTS) {
          if (literal.text.toLowerCase().includes(command) && literal.text !== command) {
            reasons.push(`${path}:${literal.line} holds the test command text "${command}" inside another string: "${literal.text}"`);
          }
        }
      }
    }
  }
  return { pass: reasons.length === 0, reasons };
}

// ---- The command line -------------------------------------------------------------------------

const USAGE = [
  `usage: node wake/tools/screen-fence.mjs program --role ${ROLES.join('|')} [--real-sink] [--crate <crate folder>] --file <program>  (the listing on standard input; --crate with installed, which is judged with the site's address beside that crate)`,
  "       node wake/tools/screen-fence.mjs source <crate folder> [--installed]  (--installed: before an installed build, which needs the site's address)",
  `       node wake/tools/screen-fence.mjs both  (the development listing, the line "${BOTH_SEPARATOR}", then the installed listing, on standard input)`,
].join('\n');

/** Reads standard input whole, or nothing when it is a terminal. */
async function readInput() {
  if (process.stdin.isTTY) return '';
  const chunks = [];
  for await (const chunk of process.stdin) chunks.push(chunk);
  return Buffer.concat(chunks).toString('latin1');
}

/** Parses `--name value` and `--flag` arguments; null on anything else. */
function options(args, flags, values) {
  const out = {};
  for (let i = 0; i < args.length; i++) {
    const name = args[i].replace(/^--/, '');
    if (!args[i].startsWith('--')) return null;
    if (flags.includes(name)) out[name] = true;
    else if (values.includes(name) && i + 1 < args.length) out[name] = args[++i];
    else return null;
  }
  return out;
}

async function main(argv) {
  const [command, ...rest] = argv;
  if (command === 'source' && (rest.length === 1 || (rest.length === 2 && rest[1] === '--installed'))) {
    const installed = rest.length === 2;
    const crate = readCrate(rest[0]);
    const result = scanCrate(crate);
    // Stage 3, build step 2, Part A, as the open source plan's step 2 left it: before an installed
    // build the crate is scanned with the site's host, or fails. Without the file the scan stands
    // for the development build and the tests, which are made with the stand-in, and says so.
    const noSite = typeof crate.site !== 'string';
    // A file that is there and not of the form is a problem of the scan's own already.
    if (installed && noSite) {
      result.pass = false;
      if (!existsSync(join(rest[0], SITE_SOURCE))) {
        result.reasons.push(`the site's address is missing: make wake/${SITE_NAME} as wake/site-address.example.txt shows. The installed build is not made without it`);
      }
    }
    if (result.pass) {
      console.log('fence: the source scan passed.');
      if (noSite) console.log(`fence: there is no wake/${SITE_NAME}, so this scan stands for the development build and the tests only.`);
      return 0;
    }
    console.log('fence: the source scan FAILED');
    for (const reason of result.reasons) console.log(`  - ${reason}`);
    return 1;
  }
  if (command === 'both' && rest.length === 0) {
    const lines = (await readInput()).split(/\r?\n/);
    const parts = lines.flatMap((line, at) => (line.trim() === BOTH_SEPARATOR ? [at] : []));
    const result = parts.length === 1
      ? judgeBoth({ devListing: lines.slice(0, parts[0]).join('\n'), installedListing: lines.slice(parts[0] + 1).join('\n') })
      : { pass: false, reasons: [`the input holds ${parts.length} parting lines, not 1`], own: 0 };
    if (result.pass) {
      console.log(`fence: both programs: passed. ${result.own} installed-only names, each on a list.`);
      return 0;
    }
    console.log('fence: both programs: FAILED');
    for (const reason of result.reasons) console.log(`  - ${reason}`);
    return 1;
  }
  if (command !== 'program') {
    console.error(USAGE);
    return 1;
  }
  const opts = options(rest, ['real-sink'], ['role', 'file', 'crate']);
  if (!opts || !opts.role || !opts.file || (opts.crate && opts.role !== 'installed')) {
    console.error(USAGE);
    return 1;
  }
  const listing = await readInput();
  const reasons = [];
  let bytes = null;
  try {
    bytes = readFileSync(opts.file);
  } catch (error) {
    reasons.push(`cannot read the program: ${error.code ?? error.message}`);
  }
  // Step 2's review, finding 1: an installed program is judged with the site's host, read from
  // beside the crate as the scan reads it. No crate, no file or a bad file: no host, so it fails.
  let site;
  let said = false;
  if (opts.crate) {
    const read = readSite(opts.crate);
    if (read.missing) reasons.push(`the site's address is missing: make wake/${SITE_NAME} as wake/site-address.example.txt shows. An installed program is judged with it`);
    else if (read.problem) reasons.push(read.problem);
    else site = read.host;
    said = typeof site !== 'string';
  }
  const result = judgeProgram({ role: opts.role, realSink: Boolean(opts['real-sink']), listing, bytes, site });
  // Why there is no host was said above, when it was.
  reasons.push(...result.reasons.filter((reason) => !(said && reason === NO_SITE_HOST)));
  const label = `${basename(opts.file)} (${opts.role}${opts['real-sink'] ? ', real sink' : ''})`;
  if (reasons.length === 0) {
    console.log(`fence: ${label}: passed. ${result.dlls} DLLs, ${result.imports} imported names, both readers agree.`);
    return 0;
  }
  console.log(`fence: ${label}: FAILED`);
  for (const reason of reasons) console.log(`  - ${reason}`);
  return 1;
}

/** True when two paths name the same file once links are followed; false if either can't be read. */
function sameFile(a, b) {
  try {
    return realpathSync.native(a).toLowerCase() === realpathSync.native(b).toLowerCase();
  } catch {
    return false;
  }
}

// Run as a command only when this file is node's entry. Node finds the entry through its real
// path but leaves argv[1] as typed, so a junction, link or subst drive made the two differ, and
// the command then ended silently with exit 0. import.meta.main (Node 24.2 and later) says it
// outright; an older node compares real paths.
const self = fileURLToPath(import.meta.url);
const isMain = typeof import.meta.main === 'boolean' ? import.meta.main : Boolean(process.argv[1]) && sameFile(process.argv[1], self);
if (isMain) process.exitCode = await main(process.argv.slice(2));
