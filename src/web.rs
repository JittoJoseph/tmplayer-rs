//! The web, for pictures and descriptions. Every call has a limit in time and in size, and says
//! nothing about the viewer: only what is asked for and the app's name.

use std::time::Duration;

use ureq::Agent;

pub enum Answer {
    Body(Vec<u8>),
    /// The address is right and there is nothing there.
    Nothing,
    /// Not now. Seconds to wait, when the server said so.
    Later(u64),
}

pub struct Web(Agent);

impl Web {
    pub fn new() -> Web {
        Web::made(true, 25)
    }

    /// For devices in the house, which speak plain HTTP and answer at once or not at all.
    pub fn near() -> Web {
        Web::made(false, 6)
    }

    /// For files that take their time.
    pub fn patient() -> Web {
        Web::made(true, 1800)
    }

    fn made(secure: bool, seconds: u64) -> Web {
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(seconds)))
            .timeout_connect(Some(Duration::from_secs(8.min(seconds))))
            .http_status_as_error(false)
            .https_only(secure)
            .max_redirects(if secure { 3 } else { 0 })
            .user_agent(concat!("TMPlayer-rs/", env!("CARGO_PKG_VERSION")))
            .build();
        Web(config.into())
    }

    pub fn get(&self, url: &str, headers: &[(&str, &str)], most: u64) -> Answer {
        match self.ask(url, headers, None, most) {
            Err(e) => {
                log::info!("web: {e}");
                Answer::Later(20)
            }
            Ok(r) => match r.code {
                200..=299 => Answer::Body(r.body),
                404 | 410 => Answer::Nothing,
                code => {
                    log::info!("web: answer {code}");
                    Answer::Later(r.wait.unwrap_or(60).clamp(2, 3600))
                }
            },
        }
    }

    /// A file to read as it comes, cut off at `most` bytes.
    pub fn open(&self, url: &str, most: u64) -> Result<Box<dyn std::io::Read>, String> {
        let r = self.0.get(url).call().map_err(|e| e.to_string())?;
        match r.status().as_u16() {
            200 => Ok(Box::new(r.into_body().into_with_config().limit(most).reader())),
            code => Err(format!("answer {code}")),
        }
    }

    /// One call, with a body when there is something to send. Whatever the server answers is an
    /// answer; an error is none at all.
    pub fn ask(&self, url: &str, headers: &[(&str, &str)], send: Option<&str>, most: u64) -> Result<Reply, String> {
        let r = match send {
            Some(body) => headers.iter().fold(self.0.post(url), |r, (k, v)| r.header(*k, *v)).send(body),
            None => headers.iter().fold(self.0.get(url), |r, (k, v)| r.header(*k, *v)).call(),
        };
        let mut r = r.map_err(|e| e.to_string())?;
        let wait = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
        let body = r.body_mut().with_config().limit(most).read_to_vec().map_err(|e| e.to_string())?;
        Ok(Reply { code: r.status().as_u16(), wait, body })
    }
}

pub struct Reply {
    pub code: u16,
    /// Seconds to wait, when the server said so.
    pub wait: Option<u64>,
    pub body: Vec<u8>,
}

/// Text made safe to stand in an address.
pub fn escape(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
        out
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_in_an_address() {
        assert_eq!(super::escape("Day & Night?"), "Day%20%26%20Night%3F");
        assert_eq!(super::escape("\u{e9}"), "%C3%A9");
    }
}
