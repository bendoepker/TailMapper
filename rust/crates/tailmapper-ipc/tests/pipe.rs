//! Round trip over a real named pipe / Unix socket.

use async_trait::async_trait;
use std::sync::Arc;
use tailmapper_core::SiteId;
use tailmapper_core::backend::BackendState;
use tailmapper_ipc::{Client, Handler, PROTOCOL_VERSION, Request, Response, ServiceStatus, serve};

struct Fake;

#[async_trait]
impl Handler for Fake {
    async fn handle(&self, req: Request) -> Response {
        match req {
            Request::Status => Response::Status(ServiceStatus {
                protocol: PROTOCOL_VERSION,
                service_version: "test".into(),
                backend: "fake".into(),
                backend_state: BackendState::Running,
                connected: vec![],
            }),
            Request::Connect { site } => Response::Connected { connected: vec![site] },
            _ => Response::Error { message: "unsupported".into() },
        }
    }
}

fn endpoint() -> String {
    let id = std::process::id();
    if cfg!(windows) {
        format!(r"\\.\pipe\TailMapper-test-{id}")
    } else {
        std::env::temp_dir().join(format!("tailmapper-test-{id}.sock")).to_string_lossy().into()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn request_response_over_pipe() {
    let ep = endpoint();
    let server_ep = ep.clone();
    tokio::spawn(async move { serve(&server_ep, Arc::new(Fake)).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let mut c = Client::connect(&ep).await.unwrap();
    match c.request(&Request::Status).await.unwrap() {
        Response::Status(s) => assert_eq!(s.backend_state, BackendState::Running),
        other => panic!("{other:?}"),
    }
    // Several requests on one connection, answered in order.
    let site = SiteId("via6:7".into());
    assert_eq!(
        c.request(&Request::Connect { site: site.clone() }).await.unwrap(),
        Response::Connected { connected: vec![site] }
    );

    // A second client at the same time gets its own pipe instance.
    let mut c2 = Client::connect(&ep).await.unwrap();
    assert!(matches!(c2.request(&Request::ListSites).await.unwrap(), Response::Error { .. }));
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn second_server_on_same_name_is_refused() {
    let ep = format!(r"\\.\pipe\TailMapper-test-dup-{}", std::process::id());
    let ep2 = ep.clone();
    tokio::spawn(async move { serve(&ep2, Arc::new(Fake)).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let res = tokio::time::timeout(std::time::Duration::from_secs(2), serve(&ep, Arc::new(Fake))).await;
    assert!(matches!(res, Ok(Err(_))), "an impostor must not be able to share the pipe name");
}
