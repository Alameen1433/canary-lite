//! A stand-in for Discord that records messages and answers as told.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Instant,
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use serde_json::Value;
use tokio::net::TcpListener;

/// A status, and the number of seconds for a `Retry-After` header.
pub type Reply = (u16, Option<&'static str>);

#[derive(Clone, Default)]
pub struct FakeDiscord {
    pub url: String,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    received: Arc<Mutex<Vec<(Instant, Value)>>>,
}

impl FakeDiscord {
    /// Gives each of `replies` once, in order, then accepts everything.
    pub async fn start(replies: &[Reply]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            url: format!("http://{}/webhook-secret", listener.local_addr().unwrap()),
            replies: Arc::new(Mutex::new(replies.iter().copied().collect())),
            ..Self::default()
        };
        let app = Router::new()
            .route("/webhook-secret", post(receive))
            .with_state(fake.clone());
        tokio::spawn(async { axum::serve(listener, app).await });
        fake
    }

    /// Every request so far, including those answered with an error.
    pub fn received(&self) -> Vec<(Instant, Value)> {
        self.received.lock().unwrap().clone()
    }
}

async fn receive(State(fake): State<FakeDiscord>, Json(body): Json<Value>) -> impl IntoResponse {
    fake.received.lock().unwrap().push((Instant::now(), body));
    let (status, retry_after) = fake
        .replies
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or((200, None));
    let mut headers = HeaderMap::new();
    if let Some(seconds) = retry_after {
        headers.insert("retry-after", seconds.parse().unwrap());
    }
    (StatusCode::from_u16(status).unwrap(), headers)
}
