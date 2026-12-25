//! The stop hotkey's four forms, as plain numbers, which grant holds them, and on which desktop.
//! Design: "The stop hotkey" in docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md
//! and in docs/superpowers/specs/2026-12-19-rigwake-screen-full-access-design.md.
//!
//! A hotkey is heard only while the desktop of the thread that registered it takes input. So there
//! are two stop threads, one for the normal desktop and one for the secure desktop, and each holds
//! its own set of the same four forms.
//!
//! A stop thread (`local/hotkey.rs`, the installed build only) may hold no test, so what it
//! decides sits here, in every build, tested: the four forms' modifiers and ids, what to give back
//! before a registration, what a refused form leaves missing, whose give-back takes what, and what
//! a press does first. The stop thread only turns these numbers into the library's types and makes
//! the calls. `KeySets` is the session thread's side: which of its two sets a grant holds, and the
//! order that fetches the one it needs. Pure: this file makes no Windows call.

use crate::control::{Forms, HotkeyOrder, KillSwitch};

/// Windows' numbers for a hotkey's modifiers, as its own. The stop thread holds each to the
/// library's constant when it is compiled.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;
/// A key held down doesn't fire the hotkey again.
pub const MOD_NOREPEAT: u32 = 0x4000;
/// Backspace's virtual key.
pub const VK_BACKSPACE: u32 = 0x08;
/// The message a hotkey's press brings, with the form's id.
pub const WM_HOTKEY: u32 = 0x0312;

/// Whether a message on a stop thread is a press of one of the four forms. The hotkeys have no
/// window, so no window is looked at: the message and the id say it (Part H, reading 12).
pub fn pressed(message: u32, id: usize) -> bool {
    message == WM_HOTKEY && FORMS.iter().any(|form| usize::try_from(form.id).is_ok_and(|own| own == id))
}

/// One form of the stop hotkey: its id with Windows, and its modifiers. The key is Backspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    pub id: i32,
    pub modifiers: u32,
}

/// Every form holds Ctrl and Alt, with no repeat.
const BASE: u32 = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;

/// The four forms, in the order of `Forms`: alone, with Shift, with Win, with both. *Why four:* a
/// Shift or a Win locked on the phone is down at the PC too, and a hotkey fires only when exactly
/// its modifiers are down.
pub const FORMS: [Form; 4] = [
    Form { id: 1, modifiers: BASE },
    Form { id: 2, modifiers: BASE | MOD_SHIFT },
    Form { id: 3, modifiers: BASE | MOD_WIN },
    Form { id: 4, modifiers: BASE | MOD_SHIFT | MOD_WIN },
];

/// The forms set in `set`, which is in `FORMS`' order.
pub fn forms_of(set: [bool; 4]) -> Forms {
    let [plain, shift, win, shift_win] = set;
    Forms { plain, shift, win, shift_win }
}

/// The desktop a stop thread stands on from its start to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopDesk {
    /// The normal desktop: stage 2's stop thread.
    Normal,
    /// The secure desktop: permission prompts, the lock screen and the sign-in screen.
    Secure,
}

impl StopDesk {
    pub const BOTH: [StopDesk; 2] = [StopDesk::Normal, StopDesk::Secure];

    /// Its word in the log.
    pub fn word(self) -> &'static str {
        match self {
            StopDesk::Normal => "normal",
            StopDesk::Secure => "secure",
        }
    }

    pub fn other(self) -> StopDesk {
        match self {
            StopDesk::Normal => StopDesk::Secure,
            StopDesk::Secure => StopDesk::Normal,
        }
    }
}

/// What a stop thread tells the session thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopNote {
    /// The answer to a registration for grant `g`: the forms Windows refused, none when all four
    /// were given. `again`: the set was taken again, after a refusal or after it made room.
    Registered { g: u64, desk: StopDesk, again: bool, missing: Forms },
    /// Grant `g`'s set on `desk` is given back, so the other desktop's can be taken.
    MadeRoom { g: u64, desk: StopDesk },
    /// The secure desktop's set with no grant, for the first press: the forms Windows refused.
    FirstHeld { again: bool, missing: Forms },
    /// The stop hotkey was pressed on this desktop. The stop thread raised the stopped mark first.
    Pressed { desk: StopDesk },
    /// The thread of this desktop ended, with Windows' number, so no key is heard there from now on.
    /// It raised the stopped mark first. On the way out it says so too, and nobody listens.
    Ended { desk: StopDesk, err: u32 },
}

/// A press heard on a stop thread: the stopped mark goes up first, on that thread, then the note.
/// Nothing else is done there, and no key is named.
pub fn press(kill: &KillSwitch, desk: StopDesk, notes: &dyn Fn(StopNote)) {
    kill.raise();
    notes(StopNote::Pressed { desk });
}

/// Whom a stop thread holds its four forms for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Grant(u64),
    /// No grant: the secure desktop's thread, until the stop keys were heard there once.
    FirstPress,
}

/// Who holds one stop thread's four forms. Each grant's give-back names it, so one that comes late
/// can't take a newer grant's.
#[derive(Debug, Default)]
pub struct StopKeys {
    /// A holder has all four or none: a refused form gives the others back at once.
    held: Option<Holder>,
}

impl StopKeys {
    /// Carries out `order` on the stop thread of `desk`, with Windows' two calls: `register` asks for
    /// one form and says whether it was given, `give_back` gives these ids back. Gives what the thread
    /// answers. An order for the other thread does nothing.
    pub fn carry(
        &mut self,
        order: HotkeyOrder,
        desk: StopDesk,
        register: impl FnMut(Form) -> bool,
        mut give_back: impl FnMut(&[i32]),
    ) -> Option<StopNote> {
        if !order.is_for(desk) {
            return None;
        }
        match order {
            HotkeyOrder::Register { g, again, .. } => {
                let missing = self.take(Holder::Grant(g), register, give_back);
                Some(StopNote::Registered { g, desk, again, missing })
            }
            HotkeyOrder::HoldFirst { again } => {
                let missing = self.take(Holder::FirstPress, register, give_back);
                Some(StopNote::FirstHeld { again, missing })
            }
            HotkeyOrder::GiveBack { g } => {
                give_back(&self.give_back(Holder::Grant(g)));
                None
            }
            HotkeyOrder::DropFirst => {
                give_back(&self.give_back(Holder::FirstPress));
                None
            }
            HotkeyOrder::MakeRoom { g, .. } => {
                give_back(&self.give_back(Holder::Grant(g)));
                Some(StopNote::MadeRoom { g, desk })
            }
        }
    }

    /// One registration: its own four given back first, then Windows asked for each form, and what it
    /// gave of a refused set given back at once. Gives the forms missing.
    fn take(&mut self, by: Holder, register: impl FnMut(Form) -> bool, mut give_back: impl FnMut(&[i32])) -> Forms {
        give_back(&self.give_back_own());
        let given = FORMS.map(register);
        let (missing, back) = self.registered(by, given);
        give_back(&back);
        missing
    }

    /// The end of the stop thread of `desk`, whatever the reason, with Windows' number for it: the last
    /// thing the thread does. The stopped mark goes up first, so nothing more is injected for a grant
    /// whose stop key is about to go. Then its own four go back. `close` shuts the way its orders come,
    /// before the note: an order sent after it is refused, as with no thread, and one that was still
    /// waiting is answered by the note.
    #[cfg(any(test, feature = "inject"))]
    pub fn over(
        &mut self,
        (kill, desk, err): (&KillSwitch, StopDesk, u32),
        give_back: impl FnOnce(&[i32]),
        close: impl FnOnce(),
        notes: &dyn Fn(StopNote),
    ) {
        kill.raise();
        give_back(&self.give_back_own());
        close();
        notes(StopNote::Ended { desk, err });
    }

    /// Whether the four forms are held, for anyone: then a press on this desktop is heard.
    pub fn holds(&self) -> bool {
        self.held.is_some()
    }

    /// The ids to give back before a registration, and on the way out: its own four, whoever held
    /// them. A registration left over from a give-back the helper missed would otherwise fail the
    /// next grant, and the owner would be told another program took the keys. Nothing is held
    /// after.
    pub fn give_back_own(&mut self) -> [i32; 4] {
        self.held = None;
        FORMS.map(|form| form.id)
    }

    /// What Windows answered for `by`, form by form in `FORMS`' order: the forms missing, and
    /// the ids to give back at once. All four given: none missing, none back, and `by` holds them.
    /// Any refused: the refused are missing, the given go back, and nothing is held.
    fn registered(&mut self, by: Holder, given: [bool; 4]) -> (Forms, Vec<i32>) {
        let missing = forms_of(given.map(|was| !was));
        if !missing.any() {
            self.held = Some(by);
            return (missing, Vec::new());
        }
        self.held = None;
        let back = FORMS.iter().zip(given).filter(|(_, was)| *was).map(|(form, _)| form.id).collect();
        (missing, back)
    }

    /// The ids to give back when `by` is done with them: all four if it holds them, else none.
    fn give_back(&mut self, by: Holder) -> Vec<i32> {
        if self.held != Some(by) {
            return Vec::new();
        }
        self.held = None;
        FORMS.iter().map(|form| form.id).collect()
    }
}

/// The answer to `order` from `desk` where no stop thread runs: every form refused. So no grant
/// stands without a real hotkey, and the secure desktop has no control until a thread holds its set.
pub fn no_thread(order: HotkeyOrder, desk: StopDesk) -> Option<StopNote> {
    StopKeys::default().carry(order, desk, |_| false, |_| {})
}

/// One of a grant's two sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Set {
    /// Not held: never asked for, refused, or given back to make room.
    #[default]
    Out,
    /// Asked for; the answer is not in.
    Asked,
    Held,
}

/// How a grant's set stands on the desktop that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    Held,
    /// An answer is awaited, on either thread.
    Waiting,
    /// Windows refused it, and nothing more is tried until the desktop changes.
    Refused,
}

/// A grant's two sets of the four forms, one on each desktop. Windows may refuse the second set
/// while the first stands. Then the first makes room once the second one's desktop shows, and the
/// second is taken again; the same on the way back. Once each way: a set refused again is not
/// asked for until the desktop changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeySets {
    normal: Set,
    secure: Set,
    /// One set is making room for this desktop's.
    room_for: Option<StopDesk>,
    /// The set this desktop needs was sought since it came.
    sought: bool,
}

impl KeySets {
    fn set(&mut self, desk: StopDesk) -> &mut Set {
        match desk {
            StopDesk::Normal => &mut self.normal,
            StopDesk::Secure => &mut self.secure,
        }
    }

    /// The set on `desk` is asked for, for the first time.
    pub fn first(&mut self, g: u64, desk: StopDesk) -> HotkeyOrder {
        *self.set(desk) = Set::Asked;
        HotkeyOrder::Register { g, desk, again: false }
    }

    fn again(&mut self, g: u64, desk: StopDesk) -> HotkeyOrder {
        *self.set(desk) = Set::Asked;
        HotkeyOrder::Register { g, desk, again: true }
    }

    /// The answer for the set on `desk`. One nobody waits for changes nothing.
    pub fn answered(&mut self, desk: StopDesk, given: bool) {
        let set = self.set(desk);
        if *set == Set::Asked {
            *set = if given { Set::Held } else { Set::Out };
        }
    }

    /// The set on `desk` is given back. Gives the order that takes the one it made room for. If the
    /// desktop changed meanwhile, the one `need`ed now is sought instead.
    pub fn room_made(&mut self, g: u64, desk: StopDesk, need: Option<StopDesk>) -> Option<HotkeyOrder> {
        let wanted = self.room_for.take_if(|wanted| *wanted == desk.other())?;
        *self.set(desk) = Set::Out;
        if need == Some(wanted) {
            return Some(self.again(g, wanted));
        }
        self.sought = false;
        need.and_then(|need| self.seek(g, need))
    }

    /// The desktop changed: what it needs may be sought once more.
    pub fn arrived(&mut self) {
        self.sought = false;
    }

    /// The order that fetches the set on `need`, if it isn't held, no answer is awaited and it wasn't
    /// sought yet: the other set makes room first if it is held.
    pub fn seek(&mut self, g: u64, need: StopDesk) -> Option<HotkeyOrder> {
        if self.stands(need) != Stand::Refused || std::mem::replace(&mut self.sought, true) {
            return None;
        }
        if *self.set(need.other()) == Set::Held {
            self.room_for = Some(need);
            return Some(HotkeyOrder::MakeRoom { g, desk: need.other() });
        }
        Some(self.again(g, need))
    }

    /// How the set on `need` stands.
    pub fn stands(&self, need: StopDesk) -> Stand {
        let held = match need {
            StopDesk::Normal => self.normal,
            StopDesk::Secure => self.secure,
        } == Set::Held;
        if self.room_for.is_some() {
            // The set that makes room may be gone already, whatever it says here.
            Stand::Waiting
        } else if held {
            Stand::Held
        } else if self.normal == Set::Asked || self.secure == Set::Asked {
            Stand::Waiting
        } else {
            Stand::Refused
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn ids() -> Vec<i32> {
        FORMS.iter().map(|form| form.id).collect()
    }

    #[test]
    fn the_four_forms_are_ctrl_alt_backspace_alone_with_shift_with_win_and_with_both() {
        // Microsoft's numbers for the modifiers and for Backspace.
        assert_eq!([MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, MOD_NOREPEAT], [0x0001, 0x0002, 0x0004, 0x0008, 0x4000]);
        assert_eq!(VK_BACKSPACE, 0x08);
        // Each form holds Ctrl and Alt, and no repeat: a key held down never fires it again.
        let base = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
        assert_eq!(FORMS.map(|form| form.modifiers), [base, base | MOD_SHIFT, base | MOD_WIN, base | MOD_SHIFT | MOD_WIN]);
        // Four ids of its own, each different, in the range Windows leaves to a program.
        let ids = ids();
        for (at, id) in ids.iter().enumerate() {
            assert!((0..=0xBFFF).contains(id), "{id}");
            assert!(!ids[..at].contains(id), "{id}");
        }
        // In the order of `Forms`, by its names in the log.
        assert_eq!(forms_of([true, false, false, false]).words(), Value::from(vec!["plain"]));
        assert_eq!(forms_of([false, true, false, false]).words(), Value::from(vec!["shift"]));
        assert_eq!(forms_of([false, false, true, false]).words(), Value::from(vec!["win"]));
        assert_eq!(forms_of([false, false, false, true]).words(), Value::from(vec!["shift_win"]));
        assert_eq!(forms_of([true; 4]), Forms::ALL);
        assert_eq!(forms_of([false; 4]), Forms::NONE);
    }

    #[test]
    fn a_press_is_the_hotkey_message_with_one_of_the_four_ids() {
        // Microsoft's number for the hotkey message.
        assert_eq!(WM_HOTKEY, 0x0312);
        for id in ids() {
            assert!(pressed(WM_HOTKEY, usize::try_from(id).unwrap()), "{id}");
        }
        // Another id, which another registration on the thread could bring: not a press.
        for other in [0, 5, 0xBFFF, usize::MAX] {
            assert!(!pressed(WM_HOTKEY, other), "{other}");
        }
        // Any other message with one of the ids: not a press. A key's own message, the quit, a timer.
        for message in [0x0100, 0x0101, 0x0012, 0x0113, 0x0311, 0x0313] {
            assert!(!pressed(message, 1), "{message:#x}");
        }
    }

    #[test]
    fn before_it_registers_it_gives_back_its_own_four() {
        let mut keys = StopKeys::default();
        // With nothing held.
        assert_eq!(keys.give_back_own().to_vec(), ids());
        // With a grant holding them, as after a give-back the helper missed.
        assert_eq!(keys.registered(Holder::Grant(1), [true; 4]), (Forms::NONE, vec![]));
        assert_eq!(keys.give_back_own().to_vec(), ids());
        // Nothing is held after: that grant's late give-back takes nothing.
        assert_eq!(keys.give_back(Holder::Grant(1)), Vec::<i32>::new());
    }

    #[test]
    fn a_refused_form_is_named_missing_and_the_given_ones_go_back() {
        let mut keys = StopKeys::default();
        let ids = ids();
        let alone = [
            Forms { plain: true, ..Forms::NONE },
            Forms { shift: true, ..Forms::NONE },
            Forms { win: true, ..Forms::NONE },
            Forms { shift_win: true, ..Forms::NONE },
        ];
        // Each form refused alone: it is missing, the other three go back at once, and the grant
        // holds nothing.
        for at in 0..4 {
            keys.give_back_own();
            let mut given = [true; 4];
            given[at] = false;
            let back: Vec<i32> = ids.iter().enumerate().filter(|(other, _)| *other != at).map(|(_, id)| *id).collect();
            assert_eq!(keys.registered(Holder::Grant(3), given), (alone[at], back), "form {at}");
            assert_eq!(keys.give_back(Holder::Grant(3)), Vec::<i32>::new(), "form {at}");
        }
        // The two forms with Win refused: both named, the two without go back.
        keys.give_back_own();
        let win = Forms { win: true, shift_win: true, ..Forms::NONE };
        assert_eq!(keys.registered(Holder::Grant(4), [true, true, false, false]), (win, vec![ids[0], ids[1]]));
        // All refused: all missing, nothing to give back.
        keys.give_back_own();
        assert_eq!(keys.registered(Holder::Grant(5), [false; 4]), (Forms::ALL, vec![]));
        assert_eq!(keys.give_back(Holder::Grant(5)), Vec::<i32>::new());
        // All given: nothing missing, and the grant holds all four until its give-back.
        keys.give_back_own();
        assert_eq!(keys.registered(Holder::Grant(6), [true; 4]), (Forms::NONE, vec![]));
        assert_eq!(keys.give_back(Holder::Grant(6)), ids);
    }

    #[test]
    fn a_give_back_for_another_grant_takes_nothing() {
        let mut keys = StopKeys::default();
        keys.give_back_own();
        assert_eq!(keys.registered(Holder::Grant(5), [true; 4]), (Forms::NONE, vec![]));
        // An older grant's give-back, come late, a newer one's, and the one for no grant.
        assert_eq!(keys.give_back(Holder::Grant(4)), Vec::<i32>::new());
        assert_eq!(keys.give_back(Holder::Grant(6)), Vec::<i32>::new());
        assert_eq!(keys.give_back(Holder::FirstPress), Vec::<i32>::new());
        // Its own takes all four, once.
        assert_eq!(keys.give_back(Holder::Grant(5)), ids());
        assert_eq!(keys.give_back(Holder::Grant(5)), Vec::<i32>::new());
        // With nothing held, nothing.
        assert_eq!(StopKeys::default().give_back(Holder::Grant(1)), Vec::<i32>::new());
    }

    /// One order on the stop thread of `desk`, with Windows giving all four forms or none: the note,
    /// and the calls made, a registration as its id and a give-back as its ids.
    fn carried(keys: &mut StopKeys, order: HotkeyOrder, desk: StopDesk, given: bool) -> (Option<StopNote>, Vec<Vec<i32>>) {
        let calls = std::cell::RefCell::new(Vec::new());
        let note = keys.carry(
            order,
            desk,
            |form| {
                calls.borrow_mut().push(vec![form.id]);
                given
            },
            |back| {
                if !back.is_empty() {
                    calls.borrow_mut().push(back.to_vec());
                }
            },
        );
        (note, calls.into_inner())
    }

    #[test]
    fn each_thread_carries_out_its_own_orders_and_a_give_back_goes_to_both() {
        use StopDesk::{Normal, Secure};
        let taken: Vec<Vec<i32>> = std::iter::once(ids()).chain(ids().into_iter().map(|id| vec![id])).collect();
        for (desk, other) in [(Normal, Secure), (Secure, Normal)] {
            let mut keys = StopKeys::default();
            // The other thread's registration and the other's room: no call, no answer.
            for order in [HotkeyOrder::Register { g: 1, desk: other, again: false }, HotkeyOrder::MakeRoom { g: 1, desk: other }] {
                assert_eq!(carried(&mut keys, order, desk, true), (None, vec![]));
            }
            // Its own: the four given back, then asked for, and the answer says where and whether again.
            for again in [false, true] {
                let (note, calls) = carried(&mut keys, HotkeyOrder::Register { g: 1, desk, again }, desk, true);
                assert_eq!(note, Some(StopNote::Registered { g: 1, desk, again, missing: Forms::NONE }));
                assert_eq!(calls, taken);
                assert!(keys.holds());
            }
            // Room made: all four go back, and the note says so after it.
            assert_eq!(carried(&mut keys, HotkeyOrder::MakeRoom { g: 1, desk }, desk, true), (Some(StopNote::MadeRoom { g: 1, desk }), vec![ids()]));
            assert!(!keys.holds());
            // Nothing held: room is there already.
            assert_eq!(carried(&mut keys, HotkeyOrder::MakeRoom { g: 1, desk }, desk, true), (Some(StopNote::MadeRoom { g: 1, desk }), vec![]));
            let (note, _) = carried(&mut keys, HotkeyOrder::Register { g: 1, desk, again: true }, desk, false);
            assert_eq!(note, Some(StopNote::Registered { g: 1, desk, again: true, missing: Forms::ALL }));
            assert!(!keys.holds());
            // A grant's end is one order, for both threads.
            carried(&mut keys, HotkeyOrder::Register { g: 2, desk, again: false }, desk, true);
            assert_eq!(carried(&mut keys, HotkeyOrder::GiveBack { g: 1 }, desk, true), (None, vec![]));
            assert_eq!(carried(&mut keys, HotkeyOrder::GiveBack { g: 2 }, desk, true), (None, vec![ids()]));
        }
        // With no grant, only the secure desktop's thread holds them.
        let mut keys = StopKeys::default();
        assert_eq!(carried(&mut keys, HotkeyOrder::HoldFirst { again: false }, Normal, true), (None, vec![]));
        let (note, calls) = carried(&mut keys, HotkeyOrder::HoldFirst { again: false }, Secure, true);
        assert_eq!((note, calls), (Some(StopNote::FirstHeld { again: false, missing: Forms::NONE }), taken.clone()));
        assert!(keys.holds());
        assert_eq!(carried(&mut keys, HotkeyOrder::DropFirst, Secure, true), (None, vec![ids()]));
        assert!(!keys.holds());
        // It never takes a grant's.
        carried(&mut keys, HotkeyOrder::Register { g: 3, desk: Secure, again: false }, Secure, true);
        assert_eq!(carried(&mut keys, HotkeyOrder::DropFirst, Secure, true), (None, vec![]));
        assert!(keys.holds());
    }

    /// Where no thread runs, the second set among them until it has one, every form is refused.
    #[test]
    fn with_no_thread_every_form_is_refused() {
        for desk in StopDesk::BOTH {
            assert_eq!(
                no_thread(HotkeyOrder::Register { g: 4, desk, again: false }, desk),
                Some(StopNote::Registered { g: 4, desk, again: false, missing: Forms::ALL })
            );
            assert_eq!(no_thread(HotkeyOrder::MakeRoom { g: 4, desk }, desk), Some(StopNote::MadeRoom { g: 4, desk }));
            assert_eq!(no_thread(HotkeyOrder::GiveBack { g: 4 }, desk), None);
        }
        assert_eq!(no_thread(HotkeyOrder::HoldFirst { again: false }, StopDesk::Secure), Some(StopNote::FirstHeld { again: false, missing: Forms::ALL }));
        assert_eq!(no_thread(HotkeyOrder::HoldFirst { again: false }, StopDesk::Normal), None);
    }

    /// Reading 8: a press on either desktop raises the stopped mark on the stop thread, before
    /// anyone hears of it. With no grant standing nothing lasts of it: the next grant is above the mark.
    #[test]
    fn a_press_on_the_secure_desktop_raises_the_stopped_mark_first() {
        for desk in [StopDesk::Secure, StopDesk::Normal] {
            let kill = KillSwitch::default();
            kill.publish(4);
            let heard = std::cell::RefCell::new(Vec::new());
            press(&kill, desk, &|note| heard.borrow_mut().push((note, kill.stopped())));
            assert_eq!(heard.into_inner(), [(StopNote::Pressed { desk }, 4)], "the mark was up when the note went");
            kill.publish(5);
            assert_eq!(kill.stopped(), 4);
        }
    }

    /// Step 3, Part F: a stop thread that ends, for whatever reason, raises the stopped mark before
    /// anything else, on its own thread. Then it gives its four back, takes no more orders, and only
    /// then says so: an order the session sends after that word is refused, and none is lost.
    #[test]
    fn a_stop_thread_that_ends_raises_the_stopped_mark_first_and_says_so_last() {
        for desk in StopDesk::BOTH {
            for holds in [true, false] {
                let kill = KillSwitch::default();
                kill.publish(4);
                let mut keys = StopKeys::default();
                carried(&mut keys, HotkeyOrder::Register { g: 4, desk, again: false }, desk, holds);
                let said = std::cell::RefCell::new(Vec::new());
                let say = |what: String| said.borrow_mut().push((what, kill.stopped()));
                keys.over((&kill, desk, 6), |back| say(format!("back {back:?}")), || say("closed".into()), &|note| say(format!("{note:?}")));
                assert!(!keys.holds());
                let ended = StopNote::Ended { desk, err: 6 };
                assert_eq!(said.into_inner(), [("back [1, 2, 3, 4]".to_string(), 4), ("closed".into(), 4), (format!("{ended:?}"), 4)], "{desk:?} {holds}");
            }
        }
    }

    const G: u64 = 7;

    fn register(desk: StopDesk, again: bool) -> Option<HotkeyOrder> {
        Some(HotkeyOrder::Register { g: G, desk, again })
    }

    /// Both sets given: each desktop has its own, and nothing is ever asked again.
    #[test]
    fn two_sets_given_need_nothing_more() {
        let mut sets = KeySets::default();
        assert_eq!(sets.stands(StopDesk::Normal), Stand::Refused);
        for desk in StopDesk::BOTH {
            assert_eq!(Some(sets.first(G, desk)), register(desk, false));
            assert_eq!(sets.stands(desk), Stand::Waiting);
            sets.answered(desk, true);
            assert_eq!(sets.stands(desk), Stand::Held);
        }
        for _ in 0..3 {
            for desk in StopDesk::BOTH {
                sets.arrived();
                assert_eq!(sets.seek(G, desk), None);
                assert_eq!(sets.stands(desk), Stand::Held);
            }
        }
    }

    /// The second set refused while the first stands: the first makes room when the second one's
    /// desktop shows, and only then is the second taken again. The same on the way back.
    #[test]
    fn a_refused_set_is_taken_again_once_the_other_made_room() {
        use StopDesk::{Normal, Secure};
        let mut sets = KeySets::default();
        sets.first(G, Normal);
        sets.answered(Normal, true);
        sets.first(G, Secure);
        sets.answered(Secure, false);
        assert_eq!(sets.stands(Normal), Stand::Held);
        for (here, there) in [(Secure, Normal), (Normal, Secure), (Secure, Normal)] {
            sets.arrived();
            assert_eq!(sets.seek(G, here), Some(HotkeyOrder::MakeRoom { g: G, desk: there }));
            assert_eq!(sets.stands(here), Stand::Waiting);
            assert_eq!(sets.stands(there), Stand::Waiting, "it may be gone already");
            assert_eq!(sets.seek(G, here), None);
            assert_eq!(sets.room_made(G, there, Some(here)), register(here, true));
            assert_eq!(sets.stands(here), Stand::Waiting);
            sets.answered(here, true);
            assert_eq!(sets.stands(here), Stand::Held);
            assert_eq!(sets.stands(there), Stand::Refused);
        }
        // Refused again there: no third try until the desktop changes.
        sets.arrived();
        sets.seek(G, Normal);
        sets.room_made(G, Secure, Some(Normal));
        sets.answered(Normal, false);
        assert_eq!(sets.stands(Normal), Stand::Refused);
        assert_eq!(sets.seek(G, Normal), None);
        // The next desktop's set has no one to make room for it: taken at once.
        sets.arrived();
        assert_eq!(sets.seek(G, Secure), register(Secure, true));
    }

    /// The desktop changes while an answer is out: nothing is asked twice at once, and what the new
    /// desktop needs comes after.
    #[test]
    fn a_change_while_an_answer_is_out_waits_for_it() {
        use StopDesk::{Normal, Secure};
        // Back on the normal desktop before the room was made.
        let refused_second = || {
            let mut sets = KeySets::default();
            sets.first(G, Normal);
            sets.answered(Normal, true);
            sets.first(G, Secure);
            sets.answered(Secure, false);
            sets.seek(G, Secure);
            sets
        };
        let mut sets = refused_second();
        sets.arrived();
        assert_eq!(sets.seek(G, Normal), None);
        assert_eq!(sets.room_made(G, Normal, Some(Normal)), register(Normal, true));
        // Off to a desktop that needs none, and then one that does.
        let mut sets = refused_second();
        assert_eq!(sets.room_made(G, Normal, None), None);
        assert_eq!(sets.seek(G, Secure), register(Secure, true));
        // Back before the second answered: its answer first, then its room, then the first again.
        let mut sets = refused_second();
        sets.room_made(G, Normal, Some(Secure));
        sets.arrived();
        assert_eq!((sets.seek(G, Normal), sets.stands(Normal)), (None, Stand::Waiting));
        sets.answered(Secure, true);
        assert_eq!(sets.seek(G, Normal), Some(HotkeyOrder::MakeRoom { g: G, desk: Secure }));
        assert_eq!(sets.room_made(G, Secure, Some(Normal)), register(Normal, true));
        // Words nobody waits for.
        let before = sets;
        sets.answered(Secure, true);
        assert_eq!(sets.room_made(G, Secure, Some(Normal)), None);
        assert_eq!(sets, before);
    }
}
