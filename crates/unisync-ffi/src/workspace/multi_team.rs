//! One explicit selection per Team. No durable outbox during Undo. Once submitted,
//! ordinary per-device dispatch receipts remain authoritative for delivery.
use super::*;
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

struct FrozenTeam {
    id: Option<TeamCircleId>,
    routes: Result<Vec<TeamDispatchRoute>, String>,
}

struct Submission {
    teams: Vec<FrozenTeam>,
    review: DispatchReview,
    ttl: u64,
    policy: ShieldPolicy,
    space: SpaceId,
}

impl Submission {
    fn freeze(circles: &[TeamCircleView], args: &Map<String, Value>) -> Result<Self, String> {
        if args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "team_targets"
                    | "item_ids"
                    | "review_versions"
                    | "message"
                    | "online_only"
                    | "ttl_secs"
                    | "shield_policy"
                    | "target_space"
                    | "undo_delay_secs"
            )
        }) {
            return Err("Unexpected multi-team dispatch field".into());
        }
        let targets = args
            .get("team_targets")
            .and_then(Value::as_array)
            .filter(|v| (1..=32).contains(&v.len()))
            .ok_or("Choose 1 to 32 Teams")?;
        let items = parse_required_uuid_list(args, "item_ids", false)?;
        if items.len() > MAX_TEAM_DISPATCH_ITEMS {
            return Err("Too many items".into());
        }
        let mut review = DispatchReview::from_args(args, HashSet::new())?;
        review.require_completed_ocr = true;
        if items.iter().any(|id| !review.versions.contains_key(id)) {
            return Err("Review every selected clip before sending".into());
        }
        let message = parse_optional_trimmed_note(args, "message")?;
        if message.as_ref().is_some_and(|s| s.len() > 4096) {
            return Err("Message exceeds 4096 bytes".into());
        }
        let mut seen = HashSet::new();
        let mut teams = Vec::with_capacity(targets.len());
        for target in targets {
            let map = target.as_object();
            let id = map.and_then(|m| parse_required_team_circle_id(m, "team_id").ok());
            let routes = (|| {
                let (Some(map), Some(id)) = (map, id) else {
                    return Err("Invalid Team ID".into());
                };
                if !seen.insert(id) {
                    return Err("Duplicate Team selection".into());
                }
                if map.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "team_id"
                            | "recipient_user_ids"
                            | "recipient_device_ids"
                            | "overridden_secret_item_ids"
                            | "all_members"
                    )
                }) {
                    return Err("Unexpected Team selection field".into());
                }
                let selectors = map.contains_key("recipient_user_ids")
                    || map.contains_key("recipient_device_ids");
                if selectors == parse_optional_bool(map, "all_members")?.unwrap_or(false) {
                    return Err("Select recipients or explicitly choose all members".into());
                }
                let team = circles
                    .iter()
                    .find(|c| c.team_circle_id == id && active_circle(c))
                    .ok_or("Team Circle not found or inactive")?;
                // Overrides are always scoped to the Team the sender reviewed.
                let overrides = parse_optional_uuid_list(map, "overridden_secret_item_ids")?;
                if overrides.iter().any(|id| !items.contains(id)) {
                    return Err("Override outside the selection".into());
                }
                freeze_routes(
                    team,
                    map,
                    review.online_only,
                    &items,
                    message.clone(),
                    &overrides,
                )
            })();
            teams.push(FrozenTeam { id, routes });
        }
        Ok(Self {
            teams,
            review,
            ttl: parse_optional_u64(args, "ttl_secs")?.unwrap_or(DEFAULT_TTL_SECS),
            policy: ShieldPolicy::parse(parse_optional_string(args, "shield_policy")?.as_deref())?,
            space: parse_optional_space(args, "target_space")?,
        })
    }

    async fn submit(self, engine: Arc<UniSyncEngine>) -> Value {
        let mut jobs = Vec::new();
        for team in self.teams {
            let engine = engine.clone();
            let review = self.review.clone();
            let id = team.id;
            let job = tokio::spawn(async move {
                let routes = team.routes?;
                execute_screened_dispatch(
                    engine,
                    id.ok_or("Invalid Team ID")?,
                    self.ttl,
                    self.policy,
                    self.space,
                    review,
                    routes,
                )
                .await
            });
            jobs.push((id, job));
        }
        // Await in input order after launching all teams. Never short-circuit siblings.
        let mut results = Vec::with_capacity(jobs.len());
        for (id, job) in jobs {
            let outcome = job
                .await
                .unwrap_or_else(|_| Err("Team submission interrupted".into()));
            let (receipt, error) = match outcome {
                Ok(receipt) => (Some(receipt), None),
                Err(error) => (None, Some(error)),
            };
            results.push(json!({
                "team_id": id.map(|tid| tid.to_hex()),
                "submitted": receipt.is_some(), "receipt": receipt, "error": error,
            }));
        }
        json!({"state":"complete", "results":results})
    }
}

// An Undo token is valid for just this engine instance. Keep results briefly for
// native callers polling from a different JNI/C-ABI call. Never hold the lock across I/O.
struct Delayed {
    owner: Weak<UniSyncEngine>,
    id: Uuid,
    state_since: Instant,
    state: State,
}

enum State {
    Pending,
    Cancelled,
    Submitting,
    Complete(Value),
}

impl Delayed {
    fn expired_at(&self, now: Instant) -> bool {
        !matches!(self.state, State::Submitting)
            && now.saturating_duration_since(self.state_since) >= Duration::from_secs(300)
    }

    fn view(&self) -> Value {
        let name = match &self.state {
            State::Pending => "pending",
            State::Cancelled => "cancelled",
            State::Submitting => "submitting",
            State::Complete(result) => return result.clone(),
        };
        json!({"state":name, "undo_id":self.id})
    }
}

static DELAYED: Mutex<Vec<Delayed>> = Mutex::new(Vec::new());
const UNAVAILABLE: &str = "Dispatch window unavailable";

fn windows() -> Result<std::sync::MutexGuard<'static, Vec<Delayed>>, String> {
    let mut list = DELAYED.lock().map_err(|_| UNAVAILABLE)?;
    let now = Instant::now();
    list.retain(|w| w.owner.strong_count() > 0 && !w.expired_at(now));
    Ok(list)
}

fn reserve_window(list: &mut Vec<Delayed>, window: Delayed) -> Result<(), String> {
    if list.len() >= 128 {
        let oldest = list
            .iter()
            .enumerate()
            .filter(|(_, w)| matches!(w.state, State::Cancelled | State::Complete(_)))
            .min_by_key(|(_, w)| w.state_since)
            .map(|(i, _)| i)
            .ok_or(UNAVAILABLE)?;
        list.swap_remove(oldest);
    }
    list.push(window);
    Ok(())
}

pub(super) fn status(
    engine: &Arc<UniSyncEngine>,
    op: &str,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let id = parse_required_uuid(args, "undo_id")?;
    let mut list = windows()?;
    let window = list
        .iter_mut()
        .find(|w| w.id == id && w.owner.ptr_eq(&Arc::downgrade(engine)))
        .ok_or(UNAVAILABLE)?;
    if op == "undoMultiTeam" && matches!(window.state, State::Pending) {
        window.state = State::Cancelled;
        window.state_since = Instant::now();
    }
    Ok(window.view())
}

pub(super) async fn send(
    engine: Arc<UniSyncEngine>,
    args: Map<String, Value>,
) -> Result<Value, String> {
    let delay = parse_optional_u64(&args, "undo_delay_secs")?.unwrap_or_default();
    if delay > 30 {
        return Err("Undo delay cannot exceed 30 seconds".into());
    }
    let circles = engine
        .list_dispatch_teams()
        .await
        .map_err(|_| UNAVAILABLE)?;
    let submission = tokio::task::spawn_blocking(move || Submission::freeze(&circles, &args))
        .await
        .map_err(|_| UNAVAILABLE)??;
    if delay == 0 || submission.teams.iter().all(|t| t.routes.is_err()) {
        return Ok(submission.submit(engine).await);
    }
    let id = Uuid::new_v4();
    let owner = Arc::downgrade(&engine);
    let window = Delayed {
        owner: owner.clone(),
        id,
        state_since: Instant::now(),
        state: State::Pending,
    };
    let pending = window.view();
    {
        let mut list = windows()?;
        reserve_window(&mut list, window)?;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(delay)).await;
        {
            let Ok(mut list) = windows() else { return };
            let Some(window) = list.iter_mut().find(|w| w.id == id) else {
                return;
            };
            if !matches!(window.state, State::Pending) {
                return;
            }
            window.state = State::Submitting;
        }
        let Some(engine) = owner.upgrade() else {
            return;
        };
        let result = submission.submit(engine).await;
        if let Ok(mut list) = windows() {
            if let Some(window) = list.iter_mut().find(|w| w.id == id) {
                window.state = State::Complete(result);
                window.state_since = Instant::now();
            }
        }
    });
    Ok(pending)
}

#[test]
fn undo_capacity_reclaims_only_finished_windows() {
    let make = |state| Delayed {
        state,
        id: Uuid::new_v4(),
        owner: Weak::new(),
        state_since: Instant::now(),
    };
    let mut list = (0..128).map(|_| make(State::Pending)).collect::<Vec<_>>();
    list[0].state = State::Submitting;
    let later = Instant::now() + Duration::from_secs(301);
    assert!(!list[0].expired_at(later));
    assert!(list[1].expired_at(later));
    assert!(reserve_window(&mut list, make(State::Pending)).is_err());
    list[1].state = State::Cancelled;
    list[2].state = State::Complete(Value::Null);
    reserve_window(&mut list, make(State::Pending)).unwrap();
    reserve_window(&mut list, make(State::Pending)).unwrap();
    assert!(matches!(list[0].state, State::Submitting));
    assert_eq!(list.len(), 128);
    assert!(reserve_window(&mut list, make(State::Pending)).is_err());
}
