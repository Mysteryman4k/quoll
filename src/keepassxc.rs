//! Asks the KeePassXC app for logins, using the protocol it offers to browsers.
//! Written from the protocol's description. KeePassXC's own code is GPL, so none
//! of it may be copied here.

use std::{
    fmt,
    fs::File,
    io::{BufReader, Read, Write},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread::sleep,
    time::{Duration, Instant},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use crypto_box::{
    PublicKey, SalsaBox, SecretKey,
    aead::{Aead, AeadCore, OsRng, rand_core::RngCore},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::platform;

/// What KeePassXC knows Quoll by, once the user has approved it there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Association {
    id: String,
    key: String,
}

/// Never saved, and its `Debug` shows nothing, so it cannot end up in a log.
#[derive(Clone, Deserialize)]
pub struct Login {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub login: String,
    #[serde(default)]
    pub password: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Login(hidden)")
    }
}

/// What is happening while the user waits.
#[derive(Debug)]
pub enum Step {
    /// KeePassXC was closed, so we have started it.
    Opening,
    Locked,
    /// KeePassXC is about to ask the user to approve Quoll.
    FirstTime,
    Approved(Association),
}

/// How long KeePassXC may take to start, and the user to unlock it.
const OPEN_WAIT: Duration = Duration::from_secs(15);
const UNLOCK_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, PartialEq)]
pub enum Problem {
    NotRunning,
    Locked,
    Denied,
    NoLogins,
    Other(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Problem::NotRunning => f.write_str(
                "KeePassXC did not answer. Open it, and turn on browser integration in its settings.",
            ),
            Problem::Locked => {
                f.write_str("KeePassXC is locked. Unlock your database, then click the key again.")
            }
            Problem::Denied => f.write_str("KeePassXC did not allow it."),
            Problem::NoLogins => f.write_str("KeePassXC has no login for this site."),
            Problem::Other(text) => write!(f, "KeePassXC had a problem: {text}"),
        }
    }
}

impl From<std::io::Error> for Problem {
    fn from(_: std::io::Error) -> Self {
        Problem::NotRunning
    }
}

/// Gets the logins for a page. Blocks, because KeePassXC may ask the user first,
/// so call it from a thread. `tell` hears about each step, and an approval is told
/// at once, so it is remembered even if the next step fails. Setting `stop` ends
/// the waiting.
pub fn logins(
    page: &str,
    known: Option<Association>,
    tell: impl Fn(Step),
    stop: &AtomicBool,
) -> Result<Vec<Login>, Problem> {
    let pipe = match connect() {
        Ok(pipe) => pipe,
        Err(problem) => {
            Command::new(program().ok_or(problem)?).spawn()?;
            tell(Step::Opening);
            wait(OPEN_WAIT, stop, || connect().ok()).ok_or(Problem::NotRunning)?
        }
    };
    ask(Talk::new(pipe.try_clone()?, pipe)?, page, known, tell, stop)
}

/// Where KeePassXC is installed. Tests choose another program.
fn program() -> Option<PathBuf> {
    if let Some(program) = std::env::var_os("QUOLL_KEEPASSXC") {
        return Some(program.into()).filter(|program: &PathBuf| program.is_file());
    }
    let places = [("ProgramFiles", ""), ("LOCALAPPDATA", "Programs")];
    places.iter().find_map(|(folder, inside)| {
        let folder = PathBuf::from(std::env::var_os(folder)?).join(inside);
        Some(folder.join("KeePassXC").join("KeePassXC.exe")).filter(|program| program.is_file())
    })
}

/// Tries again every so often, until it works, time is up or the user stops it.
fn wait<T>(time: Duration, stop: &AtomicBool, mut get: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + time;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        if let Some(found) = get() {
            return Some(found);
        }
        sleep(Duration::from_millis(500));
    }
    None
}

fn connect() -> Result<File, Problem> {
    let user = std::env::var("USERNAME").unwrap_or_default();
    // Its source has the slash, but it is not clear that Windows keeps it.
    let names = ["", "/"]
        .map(|slash| format!(r"\\.\pipe\{slash}org.keepassxc.KeePassXC.BrowserServer_{user}"));
    let mut open = names.iter().map(|name| platform::open_pipe(name));
    open.find_map(Result::ok).ok_or(Problem::NotRunning)
}

fn ask<R: Read, W: Write>(
    mut talk: Talk<R, W>,
    page: &str,
    known: Option<Association>,
    tell: impl Fn(Step),
    stop: &AtomicBool,
) -> Result<Vec<Login>, Problem> {
    // The first question brings up KeePassXC's own unlock window if it is locked.
    // The later ones only look, so they do not keep bringing it up.
    let is_open = json!({ "action": "get-databasehash" });
    if talk.ask(is_open.clone()) == Err(Problem::Locked) {
        tell(Step::Locked);
        talk.quiet = true;
        let open = || (talk.ask(is_open.clone()) != Err(Problem::Locked)).then_some(());
        wait(UNLOCK_WAIT, stop, open).ok_or(Problem::Locked)?;
        talk.quiet = false;
    }
    let known = match known {
        Some(old) => {
            let check = json!({ "action": "test-associate", "id": old.id, "key": old.key });
            match talk.ask(check) {
                Ok(_) => Some(old),
                Err(Problem::Denied) => None, // removed in KeePassXC, or another database
                Err(problem) => return Err(problem),
            }
        }
        None => None,
    };
    if stop.load(Ordering::Relaxed) {
        return Err(Problem::Denied); // do not ask for approval any more
    }
    let known = match known {
        Some(known) => known,
        None => {
            let key = encode(SecretKey::generate(&mut OsRng).public_key().as_bytes());
            let mine = talk.mine.clone();
            tell(Step::FirstTime);
            let answer = talk.ask(json!({ "action": "associate", "key": mine, "idKey": key }))?;
            let id = answer["id"].as_str().unwrap_or("").to_owned();
            if id.is_empty() {
                return Err(Problem::Denied);
            }
            let new = Association { id, key };
            tell(Step::Approved(new.clone()));
            new
        }
    };
    let mut answer = talk.ask(json!({
        "action": "get-logins", "url": page, "keys": [{ "id": known.id, "key": known.key }],
    }))?;
    let logins: Vec<Login> = serde_json::from_value(answer["entries"].take())
        .map_err(|_| Problem::Other("unexpected answer".into()))?;
    if logins.is_empty() {
        return Err(Problem::NoLogins);
    }
    Ok(logins)
}

/// One conversation. Everything after the first exchange is encrypted.
struct Talk<R: Read, W: Write> {
    answers: serde_json::StreamDeserializer<'static, serde_json::de::IoRead<BufReader<R>>, Value>,
    pipe: W,
    client: String,
    /// Our public key for this conversation.
    mine: String,
    secret: SalsaBox,
    /// Do not bring up KeePassXC's unlock window.
    quiet: bool,
}

impl<R: Read, W: Write> Talk<R, W> {
    fn new(answers: R, mut pipe: W) -> Result<Self, Problem> {
        let secret = SecretKey::generate(&mut OsRng);
        let mine = encode(secret.public_key().as_bytes());
        let mut client = [0; 24];
        OsRng.fill_bytes(&mut client);
        let client = encode(&client);
        let nonce = SalsaBox::generate_nonce(&mut OsRng);
        send(
            &mut pipe,
            &json!({ "action": "change-public-keys", "publicKey": mine,
                "nonce": encode(&nonce), "clientID": client }),
        )?;
        let mut answers =
            serde_json::Deserializer::from_reader(BufReader::new(answers)).into_iter();
        let hello = next(&mut answers, "change-public-keys")?;
        check(&hello)?;
        let theirs = decode(&hello["publicKey"])
            .and_then(|bytes| PublicKey::from_slice(&bytes).ok())
            .ok_or_else(|| Problem::Other("it sent no key".into()))?;
        Ok(Self {
            answers,
            pipe,
            client,
            mine,
            secret: SalsaBox::new(&theirs, &secret),
            quiet: false,
        })
    }

    fn ask(&mut self, message: Value) -> Result<Value, Problem> {
        let broken = |what: &str| Problem::Other(what.into());
        let mut nonce = SalsaBox::generate_nonce(&mut OsRng);
        let action = message["action"].as_str().unwrap_or("").to_owned();
        let hidden = self
            .secret
            .encrypt(&nonce, message.to_string().as_bytes())
            .map_err(|_| broken("could not encrypt"))?;
        send(
            &mut self.pipe,
            &json!({ "action": action, "message": encode(&hidden), "nonce": encode(&nonce),
                "clientID": self.client, "triggerUnlock": (!self.quiet).to_string() }),
        )?;
        let answer = next(&mut self.answers, &action)?;
        check(&answer)?;
        // The answer must use our nonce plus one, so an old one cannot be replayed.
        add_one(&mut nonce);
        if decode(&answer["nonce"]).as_deref() != Some(&nonce[..]) {
            return Err(broken("the answer does not match the question"));
        }
        let hidden = decode(&answer["message"]).ok_or_else(|| broken("empty answer"))?;
        let plain = self
            .secret
            .decrypt(&nonce, &hidden[..])
            .map_err(|_| broken("could not decrypt"))?;
        let answer = serde_json::from_slice(&plain).map_err(|_| broken("unexpected answer"))?;
        check(&answer)?;
        Ok(answer)
    }
}

fn send(pipe: &mut impl Write, message: &Value) -> Result<(), Problem> {
    pipe.write_all(message.to_string().as_bytes())?;
    Ok(pipe.flush()?)
}

/// The next answer to `action`. KeePassXC also reports being locked or unlocked
/// at any time, and those messages are skipped.
fn next(
    answers: &mut impl Iterator<Item = serde_json::Result<Value>>,
    action: &str,
) -> Result<Value, Problem> {
    answers
        .map_while(Result::ok)
        .find(|answer| answer["action"] == action)
        .ok_or(Problem::NotRunning)
}

fn check(answer: &Value) -> Result<(), Problem> {
    let code = match &answer["errorCode"] {
        Value::Null => return Ok(()),
        Value::String(code) => code.clone(),
        other => other.to_string(),
    };
    Err(match code.as_str() {
        "1" => Problem::Locked,
        "6" | "8" | "10" => Problem::Denied,
        "15" => Problem::NoLogins,
        _ => Problem::Other(
            answer["error"]
                .as_str()
                .unwrap_or("unknown")
                .chars()
                .take(100)
                .collect(),
        ),
    })
}

/// Counts up by one, lowest byte first.
fn add_one(number: &mut [u8]) {
    for byte in number {
        *byte = byte.wrapping_add(1);
        if *byte != 0 {
            break;
        }
    }
}

fn encode(bytes: &[u8]) -> String {
    BASE64_STANDARD.encode(bytes)
}

fn decode(value: &Value) -> Option<Vec<u8>> {
    BASE64_STANDARD.decode(value.as_str()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonces_count_up() {
        let mut number = [255, 255, 7];
        add_one(&mut number);
        assert_eq!(number, [0, 0, 8]);
    }

    #[test]
    fn errors_are_understood() {
        assert_eq!(check(&json!({ "success": "true" })), Ok(()));
        let error = |code: Value| check(&json!({ "errorCode": code, "error": "x" }));
        assert_eq!(error(json!("1")), Err(Problem::Locked));
        assert_eq!(error(json!(15)), Err(Problem::NoLogins));
        assert_eq!(error(json!("99")), Err(Problem::Other("x".into())));
    }

    #[test]
    fn other_messages_are_skipped() {
        let mut answers = [r#"{"action":"database-locked"}"#, r#"{"action":"a","n":1}"#]
            .into_iter()
            .map(serde_json::from_str);
        assert_eq!(next(&mut answers, "a").unwrap()["n"], 1);
        assert_eq!(next(&mut answers, "a"), Err(Problem::NotRunning));
    }
}
