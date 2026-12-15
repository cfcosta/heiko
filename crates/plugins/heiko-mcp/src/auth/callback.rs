//! The browser's way back: the loopback listener the authorization
//! server redirects to, PKCE's S256 challenge, and the checks on what
//! comes back.

use std::{io, net::SocketAddr};

use heiko_ai::oauth::LoopbackListener;
pub use heiko_ai::oauth::{
    Callback,
    CallbackError,
    pkce_challenge,
    read_callback,
    valid_verifier,
};

use crate::config::LoopbackCallback;

const SUCCESS_PAGE: &str =
    "Signed in. You can close this window and go back to heiko.";

/// The loopback listener the browser comes back to. Bind it before the
/// authorization URL is made: the URL names its port.
#[derive(Debug)]
pub struct Loopback {
    inner: LoopbackListener,
    callback: LoopbackCallback,
}

impl Loopback {
    /// Listens where `callback` says; port 0 is any free port.
    pub async fn bind(callback: &LoopbackCallback) -> io::Result<Self> {
        let inner = LoopbackListener::bind_addr(SocketAddr::new(
            callback.ip(),
            callback.port(),
        ))
        .await?;
        Ok(Self {
            inner,
            callback: callback.clone(),
        })
    }

    pub fn port(&self) -> u16 {
        self.inner.port()
    }

    pub fn redirect_uri(&self) -> String {
        self.callback.redirect_uri(self.inner.port())
    }

    /// Waits for the browser to come back with `state`'s answer, tells
    /// the browser how it went, and returns the checked callback.
    /// Requests for other paths, and answers for another state, get an
    /// error page and the wait goes on: they are not this sign-in's.
    pub async fn wait(&self, state: &str) -> Result<Callback, CallbackError> {
        loop {
            match self
                .inner
                .wait_for_callback(
                    self.callback.path(),
                    SUCCESS_PAGE,
                    |target| read_callback(target, self.callback.path(), state),
                )
                .await
            {
                Ok(outcome) => return outcome,
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(50))
                        .await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_rfc_7636_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
