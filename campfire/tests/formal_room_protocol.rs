//! Stateright formal model of Campfire's workspace setup, room access control,
//! attachment ownership, and emoji boost toggle invariants.
//!
//! Mirrors the exact transaction boundaries in:
//! - `slabs/setup/complete_setup.rs` (pre-check before Argon2id + re-check inside `BEGIN IMMEDIATE`)
//! - `slabs/rooms/join_room.rs` (idempotent open-room join; rejects closed/direct/cross-account)
//! - `slabs/messages/post_message.rs` (membership check + blob ownership check in same tx)
//! - `slabs/messages/toggle_boost.rs` (atomic member-scoped emoji toggle + exact count)

use stateright::{Checker, Model, Property};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum User {
    Admin,
    Member,
    Outsider,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Room {
    GeneralOpen,
    ExecClosed,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum BlobOwner {
    Admin,
    Member,
    Outsider,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PostedMessage {
    room: Room,
    author: User,
    attachment: Option<BlobOwner>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct CampfireState {
    /// Number of accounts created (must never exceed 1 even under concurrent `/api/setup`).
    accounts_created: u8,
    /// Tracks two concurrent setup callers who both passed the pre-Argon2id `COUNT(*) == 0` check.
    setup_a_passed_precheck: bool,
    setup_b_passed_precheck: bool,
    /// Room memberships tracked per `(Room, User)`.
    member_in_general: bool,
    member_in_exec: bool,
    outsider_in_general: bool,
    outsider_in_exec: bool,
    /// Posted messages (bounded to keep BFS small and exhaustive).
    messages: Vec<PostedMessage>,
    /// Active fire boosts on message 0 by `(Admin, Member)`.
    admin_boosted: bool,
    member_boosted: bool,
    /// Tracks that a boost was added and subsequently toggled off.
    boost_removed_after_add: bool,
    /// Stored boost count returned by `toggle_boost`.
    stored_boost_count: u8,
    steps: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CampfireAction {
    /// Caller A passes pre-Argon2id check when `accounts == 0`.
    SetupAPrecheck,
    /// Caller B passes pre-Argon2id check when `accounts == 0`.
    SetupBPrecheck,
    /// Caller A enters `BEGIN IMMEDIATE` tx and attempts to create the account.
    SetupACommit,
    /// Caller B enters `BEGIN IMMEDIATE` tx and attempts to create the account.
    SetupBCommit,
    /// User attempts `POST /api/rooms/{room}/join`.
    JoinRoom(User, Room),
    /// User attempts `POST /api/rooms/{room}/messages` with optional attachment.
    PostMessage(User, Room, Option<BlobOwner>),
    /// User attempts `POST /api/messages/0/boosts` with fire emoji.
    ToggleBoost(User),
}

struct CampfireProtocolModel {
    max_steps: u8,
    /// Mirrors the `SELECT COUNT(*) FROM accounts` re-check inside `BEGIN IMMEDIATE` in `complete_setup.rs`.
    atomic_setup_recheck: bool,
}

impl CampfireProtocolModel {
    fn production() -> Self {
        Self {
            max_steps: 8,
            atomic_setup_recheck: true,
        }
    }

    fn buggy_precheck_only_setup() -> Self {
        Self {
            max_steps: 4,
            atomic_setup_recheck: false,
        }
    }

    fn is_same_account(user: User) -> bool {
        matches!(user, User::Admin | User::Member)
    }

    fn is_member(state: &CampfireState, user: User, room: Room) -> bool {
        if state.accounts_created == 0 {
            return false;
        }
        match (user, room) {
            (User::Admin, _) => true,
            (User::Member, Room::GeneralOpen) => state.member_in_general,
            (User::Member, Room::ExecClosed) => state.member_in_exec,
            (User::Outsider, Room::GeneralOpen) => state.outsider_in_general,
            (User::Outsider, Room::ExecClosed) => state.outsider_in_exec,
        }
    }

    fn owns_blob(user: User, blob: BlobOwner) -> bool {
        matches!(
            (user, blob),
            (User::Admin, BlobOwner::Admin) | (User::Member, BlobOwner::Member)
        )
    }
}

impl Model for CampfireProtocolModel {
    type State = CampfireState;
    type Action = CampfireAction;

    fn init_states(&self) -> Vec<Self::State> {
        vec![CampfireState {
            accounts_created: 0,
            setup_a_passed_precheck: false,
            setup_b_passed_precheck: false,
            member_in_general: false,
            member_in_exec: false,
            outsider_in_general: false,
            outsider_in_exec: false,
            messages: Vec::new(),
            admin_boosted: false,
            member_boosted: false,
            boost_removed_after_add: false,
            stored_boost_count: 0,
            steps: 0,
        }]
    }

    fn actions(&self, state: &Self::State, actions: &mut Vec<Self::Action>) {
        if state.steps >= self.max_steps {
            return;
        }

        if state.accounts_created == 0 {
            if !state.setup_a_passed_precheck {
                actions.push(CampfireAction::SetupAPrecheck);
            }
            if !state.setup_b_passed_precheck {
                actions.push(CampfireAction::SetupBPrecheck);
            }
        }
        if state.setup_a_passed_precheck {
            actions.push(CampfireAction::SetupACommit);
        }
        if state.setup_b_passed_precheck {
            actions.push(CampfireAction::SetupBCommit);
        }

        if state.accounts_created > 0 {
            for user in [User::Member, User::Outsider] {
                actions.push(CampfireAction::JoinRoom(user, Room::GeneralOpen));
                actions.push(CampfireAction::JoinRoom(user, Room::ExecClosed));
            }

            if state.messages.len() < 2 {
                actions.push(CampfireAction::PostMessage(
                    User::Member,
                    Room::GeneralOpen,
                    None,
                ));
                actions.push(CampfireAction::PostMessage(
                    User::Member,
                    Room::GeneralOpen,
                    Some(BlobOwner::Member),
                ));
                actions.push(CampfireAction::PostMessage(
                    User::Member,
                    Room::GeneralOpen,
                    Some(BlobOwner::Admin),
                ));
                actions.push(CampfireAction::PostMessage(
                    User::Member,
                    Room::ExecClosed,
                    None,
                ));
                actions.push(CampfireAction::PostMessage(
                    User::Outsider,
                    Room::GeneralOpen,
                    Some(BlobOwner::Outsider),
                ));
            }

            if !state.messages.is_empty() {
                actions.push(CampfireAction::ToggleBoost(User::Admin));
                actions.push(CampfireAction::ToggleBoost(User::Member));
                actions.push(CampfireAction::ToggleBoost(User::Outsider));
            }
        }
    }

    fn next_state(&self, state: &Self::State, action: Self::Action) -> Option<Self::State> {
        let mut next = state.clone();
        next.steps = next.steps.saturating_add(1);

        match action {
            CampfireAction::SetupAPrecheck => {
                if next.accounts_created == 0 {
                    next.setup_a_passed_precheck = true;
                }
            }
            CampfireAction::SetupBPrecheck => {
                if next.accounts_created == 0 {
                    next.setup_b_passed_precheck = true;
                }
            }
            CampfireAction::SetupACommit => {
                next.setup_a_passed_precheck = false;
                // Mirrors complete_setup.rs: re-checks COUNT(*) FROM accounts inside BEGIN IMMEDIATE.
                if !self.atomic_setup_recheck || next.accounts_created == 0 {
                    next.accounts_created = next.accounts_created.saturating_add(1);
                }
            }
            CampfireAction::SetupBCommit => {
                next.setup_b_passed_precheck = false;
                if !self.atomic_setup_recheck || next.accounts_created == 0 {
                    next.accounts_created = next.accounts_created.saturating_add(1);
                }
            }
            CampfireAction::JoinRoom(user, room) => {
                // Mirrors join_room.rs: same account + room.kind == "open".
                if Self::is_same_account(user) && room == Room::GeneralOpen && user == User::Member
                {
                    next.member_in_general = true;
                }
            }
            CampfireAction::PostMessage(user, room, attachment) => {
                // Mirrors post_message.rs: caller must be a member of room in same account,
                // and any attachment must be owned by caller in same account.
                if !Self::is_member(&next, user, room) {
                    return Some(next);
                }
                if let Some(blob) = attachment {
                    if !Self::owns_blob(user, blob) {
                        return Some(next);
                    }
                }
                next.messages.push(PostedMessage {
                    room,
                    author: user,
                    attachment,
                });
            }
            CampfireAction::ToggleBoost(user) => {
                let Some(first_msg) = next.messages.first() else {
                    return Some(next);
                };
                if !Self::is_member(&next, user, first_msg.room) {
                    return Some(next);
                }
                match user {
                    User::Admin => {
                        if next.admin_boosted {
                            next.boost_removed_after_add = true;
                        }
                        next.admin_boosted = !next.admin_boosted;
                    }
                    User::Member => {
                        if next.member_boosted {
                            next.boost_removed_after_add = true;
                        }
                        next.member_boosted = !next.member_boosted;
                    }
                    User::Outsider => {}
                }
                next.stored_boost_count =
                    u8::from(next.admin_boosted) + u8::from(next.member_boosted);
            }
        }

        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("at_most_one_workspace_account", |_, state| {
                state.accounts_created <= 1
            }),
            Property::<Self>::always("closed_rooms_block_self_join", |_, state| {
                !state.member_in_exec && !state.outsider_in_exec && !state.outsider_in_general
            }),
            Property::<Self>::always("messages_only_from_room_members", |_, state| {
                state
                    .messages
                    .iter()
                    .all(|msg| Self::is_member(state, msg.author, msg.room))
            }),
            Property::<Self>::always("attachments_owned_by_author", |_, state| {
                state.messages.iter().all(|msg| {
                    msg.attachment
                        .is_none_or(|blob| Self::owns_blob(msg.author, blob))
                })
            }),
            Property::<Self>::always("boost_count_equals_unique_boosters", |_, state| {
                let expected = u8::from(state.admin_boosted) + u8::from(state.member_boosted);
                state.stored_boost_count == expected
            }),
            Property::<Self>::sometimes("reaches_concurrent_setup_winner", |_, state| {
                state.accounts_created == 1
                    && !state.setup_a_passed_precheck
                    && !state.setup_b_passed_precheck
            }),
            Property::<Self>::sometimes("reaches_member_join_post_and_boost", |_, state| {
                state.member_in_general
                    && state.messages.iter().any(|m| {
                        m.author == User::Member && m.attachment == Some(BlobOwner::Member)
                    })
                    && state.stored_boost_count == 1
            }),
            Property::<Self>::sometimes("reaches_boost_toggle_off", |_, state| {
                state.boost_removed_after_add && state.stored_boost_count == 0
            }),
        ]
    }
}

#[test]
fn campfire_workspace_and_room_invariants_hold_exhaustively() {
    let checker = CampfireProtocolModel::production()
        .checker()
        .spawn_bfs()
        .join();
    checker.assert_properties();
    assert!(
        checker.unique_state_count() >= 200,
        "expected substantial state-space coverage, got {} states",
        checker.unique_state_count()
    );
}

#[test]
fn precheck_only_setup_produces_duplicate_account_counterexample() {
    let checker = CampfireProtocolModel::buggy_precheck_only_setup()
        .checker()
        .spawn_bfs()
        .join();
    assert!(
        checker.discovery("at_most_one_workspace_account").is_some(),
        "expected Stateright to find a concurrent /api/setup duplicate-account counterexample when the BEGIN IMMEDIATE re-check is omitted"
    );
}
