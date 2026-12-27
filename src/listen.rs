//! Keeps an agent listening for the user's comments: the wait behind `wait_for_feedback`, and what
//! the server tells the agent so that it goes back to waiting by itself.
//!
//! A server cannot start an agent, only answer it. So every answer that ends a piece of work says
//! to wait again, and a wait ends by itself when there is nobody left to wait for.
use crate::ipc::{IpcRequest, IpcResponse};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Time between two questions to the window.
pub const POLL: Duration = Duration::from_millis(500);
/// A window that closes may only be restarting.
const CLOSED_FOR: Duration = Duration::from_secs(8);
/// How often a waiting agent's program hears that the call is still alive.
const SIGN_OF_LIFE: Duration = Duration::from_secs(20);
/// Seconds to wait when the agent does not say. Overrides what is known about its program.
pub const WAIT_SETTING: &str = "RUST_MODELER_WAIT_SECONDS";
/// What to say to an agent to get it started; the window offers it to copy.
pub const START: &str = "Listen for my comments in Spatial Studio and keep listening until I tell you to stop.";

/// How long to wait before the agent has to ask again. Every time it does costs the user a turn,
/// so as long as its program allows.
fn default_wait(client: &str) -> f64 {
    let setting = std::env::var(WAIT_SETTING)
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite());
    setting.unwrap_or(match client {
        // Goes on for as long as it gets signs of life, in the background after two minutes.
        c if c.starts_with("claude") => 3600.0,
        // Gives up on any call after a minute, unless `tool_timeout_sec` says otherwise.
        c if c.starts_with("codex") => 50.0,
        _ => 600.0,
    })
}

/// One `wait_for_feedback` call. `poll` it until it has an answer.
pub struct Wait {
    since: Option<u64>,
    started: Instant,
    timeout: Duration,
    asked: bool,
    failures: u32,
    /// When the window was last there. `None`: it never was, the scene file is being watched.
    window: Option<Instant>,
}

impl Wait {
    pub fn new(args: &Value, client: &str) -> Self {
        let seconds = args["timeout_seconds"]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or_else(|| default_wait(client));
        Self {
            since: args["since_batch"].as_u64(),
            started: Instant::now(),
            timeout: Duration::from_secs_f64(seconds.clamp(1.0, 3600.0)),
            asked: false,
            failures: 0,
            window: None,
        }
    }

    /// The agent got the comments up to this batch another way.
    fn handled(&mut self, batch: u64) {
        self.since = Some(batch);
    }

    pub fn poll(&mut self, call: &mut impl FnMut(&IpcRequest) -> IpcResponse) -> Option<IpcResponse> {
        self.poll_at(call, Instant::now())
    }

    fn poll_at(&mut self, call: &mut impl FnMut(&IpcRequest) -> IpcResponse, now: Instant) -> Option<IpcResponse> {
        let state = call(&IpcRequest { tool: "get_feedback_state".into(), args: json!({"new_wait": !self.asked}) });
        if !state.ok {
            // The window may be closing at this very moment.
            self.failures += 1;
            return (self.failures > 5).then_some(state);
        }
        self.asked = true;
        self.failures = 0;
        if state.data["window"] == true {
            self.window = Some(now);
        }
        let batch = state.data["feedback_batch"].as_u64().unwrap_or(0);
        let open = state.data["open_comments"].as_u64().unwrap_or(0);
        // Switching to a new or older project can reset `feedback_batch` below `since`.
        // Re-baseline so subsequent feedback wakes the wait, and wake immediately if open comments exist.
        let mut wake = self.since.map_or(open > 0, |since| batch > since);
        if self.since.is_some_and(|since| batch < since) {
            self.since = Some(batch);
            if open > 0 {
                wake = true;
            }
        }
        if wake {
            let mut resp = call(&IpcRequest { tool: "get_comments".into(), args: json!({}) });
            if !resp.ok {
                self.failures += 1;
                return (self.failures > 5).then_some(resp);
            }
            self.failures = 0;
            let final_batch = resp.data["feedback_batch"].as_u64().filter(|&b| b >= batch).unwrap_or(batch);
            if let Some(data) = resp.data.as_object_mut() {
                data.insert("woke".into(), json!(true));
            }
            let mut message = format!("New feedback (batch {final_batch}). {}", resp.message);
            if let Some(label) = state.data["review_pending"].as_str() {
                message += &format!(
                    " The user is still reviewing “{label}”, and you cannot begin a revision until they have. \
                     Answer what needs no change to the model, then call wait_for_feedback with since_batch {final_batch}: \
                     their decision wakes it."
                );
            }
            resp.message = message;
            return Some(resp);
        }
        let ended = |message: String, closed: bool| {
            let data = json!({"woke": false, "window_closed": closed, "feedback_batch": batch, "open_comments": open});
            Some(IpcResponse::success(message, data))
        };
        if self.window.is_some_and(|seen| now.saturating_duration_since(seen) >= CLOSED_FOR) {
            return ended(
                "The user closed the window, so there is nothing to listen for. Stop here and do not wait again until they ask for it.".into(),
                true,
            );
        }
        if now.saturating_duration_since(self.started) >= self.timeout {
            let since = self.since.unwrap_or(batch);
            return ended(
                format!("No new feedback yet, which is normal. Keep listening: call wait_for_feedback again now with since_batch {since}, without telling the user."),
                false,
            );
        }
        None
    }
}

/// Waits in this process, for `--cmd`.
pub fn wait_for_feedback(args: &Value, mut call: impl FnMut(&IpcRequest) -> IpcResponse) -> IpcResponse {
    if let Err(err) = crate::tool_check::check_args("wait_for_feedback", args) {
        return IpcResponse::error(err);
    }
    let mut wait = Wait::new(args, "");
    loop {
        if let Some(answer) = wait.poll(&mut call) {
            return answer;
        }
        std::thread::sleep(POLL);
    }
}

/// What to do after a tool that ends a piece of work.
fn next_step(tool: &str, args: &Value, response: &IpcResponse, handled: u64) -> Option<String> {
    if !response.ok {
        return None;
    }
    let wait = format!("call wait_for_feedback with since_batch {handled}");
    match tool {
        "finish_revision" => Some(format!(
            "Do not end your turn: {wait}. It wakes you when the user accepts this, asks for changes or sends more comments. Go on like this until they tell you to stop."
        )),
        "update_comment" if args["reply"].is_string() => Some(format!(
            "Go on with the other comments. When none is left, do not end your turn: {wait}. The user's answer wakes it."
        )),
        "resolve_comment" => Some(format!("When no comment is left, do not end your turn: {wait}.")),
        "launch_gui_window" => Some("The user can comment in the window now. To hear from them, call wait_for_feedback, and again after every answer, until they tell you to stop.".into()),
        _ => None,
    }
}

/// A `wait_for_feedback` call that has not been answered yet.
struct Pending {
    id: Value,
    wait: Wait,
    /// Set when the agent's program wants to hear that the call is alive.
    token: Option<Value>,
    told: Instant,
}

/// What the server knows about the agent it talks to.
#[derive(Default)]
pub struct Listener {
    client: String,
    /// The batch the agent has seen last.
    handled: u64,
    pending: Option<Pending>,
}

impl Listener {
    pub fn connected(&mut self, params: &Value) {
        self.client = params["clientInfo"]["name"].as_str().unwrap_or_default().to_lowercase();
    }

    pub fn is_waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Starts a wait. Returns the call it replaces with its answer: two of them would hand the
    /// same comments to the agent twice.
    pub fn start(&mut self, id: Value, params: &Value) -> Option<(Value, IpcResponse)> {
        let wait = Wait::new(&params["arguments"], &self.client);
        let token = params
            .pointer("/_meta/progressToken")
            .filter(|v| v.is_string() || v.is_number())
            .cloned();
        let old = self.pending.replace(Pending { id, wait, token, told: Instant::now() })?;
        let answer = IpcResponse::success("A newer wait_for_feedback has taken over. Nothing to do.", json!({"woke": false}));
        Some((old.id, answer))
    }

    /// The agent's program gave up on a call, for example because the user pressed Escape.
    pub fn cancel(&mut self, id: &Value) {
        if self.pending.as_ref().is_some_and(|p| p.id == *id) {
            self.pending = None;
        }
    }

    /// The answer to the wait, once there is one.
    pub fn poll(&mut self, call: &mut impl FnMut(&IpcRequest) -> IpcResponse) -> Option<(Value, IpcResponse)> {
        let answer = self.pending.as_mut()?.wait.poll(call)?;
        let id = self.pending.take()?.id;
        self.saw(&answer);
        Some((id, answer))
    }

    /// The message that keeps the call alive, when it is time for one.
    pub fn sign_of_life(&mut self) -> Option<Value> {
        let p = self.pending.as_mut()?;
        let token = p.token.as_ref()?;
        if p.told.elapsed() < SIGN_OF_LIFE {
            return None;
        }
        p.told = Instant::now();
        Some(json!({
            "jsonrpc": "2.0",
            "method": "notifications/progress",
            "params": {
                "progressToken": token,
                "progress": p.wait.started.elapsed().as_secs(),
                "message": "Listening for comments in Spatial Studio"
            }
        }))
    }

    fn saw(&mut self, response: &IpcResponse) {
        if response.ok && let Some(batch) = response.data["feedback_batch"].as_u64() {
            self.handled = batch;
        }
    }

    /// Notes what the agent got from a tool, and says what it should do next.
    pub fn after(&mut self, req: &IpcRequest, response: &IpcResponse) -> Option<String> {
        if req.tool == "get_comments" {
            self.saw(response);
            if let Some(p) = &mut self.pending {
                p.wait.handled(self.handled);
            }
        }
        // It waits in the background already.
        if self.is_waiting() {
            return None;
        }
        next_step(&req.tool, &req.args, response, self.handled)
    }
}

/// Prompts show up as commands in the agent's program, `/mcp__rust-modeler__listen` in Claude Code.
pub fn prompts() -> Value {
    json!([{
        "name": "listen",
        "title": "Listen for comments",
        "description": "Work on the comments you leave in Spatial Studio, and keep listening for more until you say stop"
    }])
}

pub fn prompt(name: &str) -> Option<Value> {
    (name == "listen").then(|| {
        let text = format!(
            "{START} Open the window with launch_gui_window if it is not open. Then call wait_for_feedback, \
             work on what it returns as your instructions for Spatial Studio describe, and call it again with \
             the last feedback_batch. Never end your turn just because a revision is finished or a wait returned \
             nothing."
        );
        json!({
            "description": "Listen for comments",
            "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that answers from these numbers.
    #[derive(Clone)]
    struct Fake {
        window: bool,
        batch: u64,
        open: u64,
        review: Option<&'static str>,
    }

    fn call(f: &Fake) -> impl FnMut(&IpcRequest) -> IpcResponse + use<> {
        let f = f.clone();
        move |_| {
            let data = json!({"window": f.window, "feedback_batch": f.batch, "open_comments": f.open, "review_pending": f.review});
            IpcResponse::success("", data)
        }
    }

    const QUIET: Fake = Fake { window: true, batch: 4, open: 1, review: None };

    #[test]
    fn a_wait_ends_with_comments_a_closed_window_or_its_time() {
        let start = Instant::now();
        let after = |secs: u64| start + Duration::from_secs(secs);
        let mut wait = Wait::new(&json!({"since_batch": 4, "timeout_seconds": 100}), "claude-code");
        assert!(wait.poll_at(&mut call(&QUIET), after(1)).is_none());

        // Restarting the window does not end it, closing it does.
        let closed = Fake { window: false, ..QUIET };
        assert!(wait.poll_at(&mut call(&closed), after(6)).is_none());
        assert!(wait.poll_at(&mut call(&QUIET), after(8)).is_none());
        let end = wait.poll_at(&mut call(&closed), after(20)).unwrap();
        assert_eq!((&end.data["woke"], &end.data["window_closed"]), (&json!(false), &json!(true)));
        assert!(end.message.contains("Stop here"));

        // Without a window it was the scene file all along.
        let mut wait = Wait::new(&json!({"since_batch": 4, "timeout_seconds": 100}), "");
        assert!(wait.poll_at(&mut call(&closed), after(50)).is_none());
        let end = wait.poll_at(&mut call(&closed), after(200)).unwrap();
        assert!(end.message.contains("again now with since_batch 4"), "{}", end.message);

        // Comments that cannot be started yet come with the reason.
        let sent = Fake { batch: 5, review: Some("Red wheel"), ..QUIET };
        let end = Wait::new(&json!({"since_batch": 4}), "").poll(&mut call(&sent)).unwrap();
        assert_eq!(end.data["woke"], true);
        assert!(end.message.contains("still reviewing “Red wheel”") && end.message.contains("since_batch 5"));
    }

    #[test]
    fn a_window_that_does_not_answer_is_asked_again() {
        let mut wait = Wait::new(&json!({"since_batch": 4}), "");
        let mut broken = |_: &IpcRequest| IpcResponse::error("The live editor did not reply");
        assert!((0..5).all(|_| wait.poll(&mut broken).is_none()));
        assert!(!wait.poll(&mut broken).unwrap().ok);
    }

    #[test]
    fn every_program_waits_as_long_as_it_can() {
        let seconds = |client| Wait::new(&json!({}), client).timeout.as_secs();
        assert_eq!((seconds("claude-code"), seconds("codex-mcp-client"), seconds("cursor")), (3600, 50, 600));
        assert_eq!(Wait::new(&json!({"timeout_seconds": 5}), "claude-code").timeout.as_secs(), 5);
    }

    #[test]
    fn the_agent_is_sent_back_to_waiting() {
        let mut l = Listener::default();
        let mut after = |tool: &str, args: Value, data: Value| {
            l.after(&IpcRequest { tool: tool.into(), args }, &IpcResponse::success("", data))
        };
        assert_eq!(after("get_comments", json!({}), json!({"feedback_batch": 7})), None);
        assert!(after("finish_revision", json!({}), json!({})).unwrap().contains("since_batch 7"));
        assert!(after("update_comment", json!({"reply": "Which one?"}), json!({})).unwrap().contains("since_batch 7"));
        assert_eq!(after("update_comment", json!({"status": "open"}), json!({})), None);
        assert_eq!(after("add_primitive", json!({}), json!({})), None);

        // With a wait in the background there is nothing to remind it of, and what it has read
        // meanwhile does not wake that one.
        assert!(l.start(json!(1), &json!({"arguments": {"since_batch": 7}})).is_none());
        let finish = IpcRequest { tool: "finish_revision".into(), args: json!({}) };
        assert_eq!(l.after(&finish, &IpcResponse::success("", json!({}))), None);
        let sent = Fake { batch: 8, ..QUIET };
        let read = IpcRequest { tool: "get_comments".into(), args: json!({}) };
        l.after(&read, &IpcResponse::success("", json!({"feedback_batch": 8})));
        assert!(l.poll(&mut call(&sent)).is_none());
        // A second wait takes over from the first.
        assert_eq!(l.start(json!(2), &json!({"arguments": {"since_batch": 7}})).unwrap().0, 1);
        assert_eq!(l.poll(&mut call(&sent)).unwrap().0, 2);
        assert!(!l.is_waiting());
    }

    #[test]
    fn switching_to_a_project_with_lower_batch_does_not_blind_wait() {
        let start = Instant::now();
        let after = |secs: u64| start + Duration::from_secs(secs);
        // Project A was at batch 5; user opens empty Project B at batch 0.
        let mut wait = Wait::new(&json!({"since_batch": 5, "timeout_seconds": 60}), "");
        let empty_b = Fake { window: true, batch: 0, open: 0, review: None };
        assert!(wait.poll_at(&mut call(&empty_b), after(1)).is_none());
        // User sends a comment in Project B (batch becomes 1 < 5): must wake!
        let sent_b = Fake { window: true, batch: 1, open: 1, review: None };
        let woke = wait.poll_at(&mut call(&sent_b), after(2)).unwrap();
        assert_eq!(woke.data["woke"], true);
        assert!(woke.message.contains("batch 1"), "{}", woke.message);

        // Opening Project C that already has open comments at batch 2 < 5 wakes immediately.
        let mut wait2 = Wait::new(&json!({"since_batch": 5, "timeout_seconds": 60}), "");
        let open_c = Fake { window: true, batch: 2, open: 1, review: None };
        let woke2 = wait2.poll_at(&mut call(&open_c), after(1)).unwrap();
        assert_eq!(woke2.data["woke"], true);

        // Listener::saw lowers handled when switching to a lower-batch project.
        let mut l = Listener::default();
        let read = IpcRequest { tool: "get_comments".into(), args: json!({}) };
        l.after(&read, &IpcResponse::success("", json!({"feedback_batch": 5})));
        l.after(&read, &IpcResponse::success("", json!({"feedback_batch": 1})));
        let finish = IpcRequest { tool: "finish_revision".into(), args: json!({}) };
        assert!(l.after(&finish, &IpcResponse::success("", json!({}))).unwrap().contains("since_batch 1"));
    }

    #[test]
    fn wait_handles_null_progress_token_failed_get_comments_and_bad_args() {
        // Null progressToken must be ignored instead of emitting invalid MCP progress notifications.
        let mut l = Listener::default();
        l.start(json!(1), &json!({"arguments": {}, "_meta": {"progressToken": null}}));
        l.pending.as_mut().unwrap().told -= SIGN_OF_LIFE + Duration::from_secs(1);
        assert!(l.sign_of_life().is_none());

        // Transient failure on first poll keeps new_wait=true, and failed get_comments retries.
        let mut wait = Wait::new(&json!({"since_batch": 0}), "");
        let mut calls = 0;
        let mut new_wait_flags = Vec::new();
        let mut responder = |req: &IpcRequest| {
            calls += 1;
            if req.tool == "get_feedback_state" {
                new_wait_flags.push(req.args["new_wait"].as_bool());
                if calls == 1 {
                    return IpcResponse::error("restarting");
                }
                return IpcResponse::success("", json!({"window": true, "feedback_batch": 1, "open_comments": 1}));
            }
            if calls == 3 {
                return IpcResponse::error("transient get_comments failure");
            }
            IpcResponse::success("ok", json!({"feedback_batch": 2, "comments": []}))
        };
        assert!(wait.poll(&mut responder).is_none());
        assert!(wait.poll(&mut responder).is_none());
        let resp = wait.poll(&mut responder).unwrap();
        assert!(resp.ok);
        assert!(resp.message.contains("batch 2"), "{}", resp.message);
        assert_eq!(new_wait_flags, [Some(true), Some(true), Some(false)]);

        // Invalid args in --cmd helper are rejected instead of silently ignored.
        let bad = wait_for_feedback(&json!({"since": 4}), |_| unreachable!());
        assert!(!bad.ok);
    }
}
