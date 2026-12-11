//! Its own test binary: the tracing subscriber it installs is global to the process.

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use common::fixtures;
use laravel::testing::prelude::*;
use laravel_pbac::{HasRoles, LogOn, Pbac, Place, Role};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn captured() -> &'static Captured {
    static CAPTURED: OnceLock<Captured> = OnceLock::new();
    CAPTURED.get_or_init(|| {
        let captured = Captured::default();
        let writer = captured.clone();
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .init();
        captured
    })
}

fn logging_denials() -> Application {
    captured();
    common::configure()
        .with_envs([("PBAC_TRACE_LOG", "true"), ("PBAC_TRACE_LOG_ON", "deny")])
        .create()
}

#[laravel::test(app = logging_denials)]
async fn denials_are_logged_when_enabled(app: Application) -> laravel::Result<()> {
    assert_eq!(app.resolve::<Pbac>().await.config().log_on, LogOn::Deny);
    let (taylor, ..) = fixtures().await?;
    let editor = Role::find_or_create("editor", Place::Global).await?;
    editor.give_permission_to("posts.edit", None).await?;
    let pbac = app.resolve::<Pbac>().await;

    assert!(!pbac.allows(&taylor, "posts.edit", None).await?);
    taylor.assign_role(&editor, Place::Global).await?;
    assert!(pbac.allows(&taylor, "posts.edit", None).await?);

    let output = String::from_utf8(captured().0.lock().unwrap().clone()).unwrap();
    let decisions: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("pbac.decision"))
        .collect();
    assert_eq!(decisions.len(), 1, "only the denial is logged: {output}");
    assert!(
        decisions[0].contains("reason=\"pbac.no_matching_role_permission\""),
        "{output}"
    );
    assert!(decisions[0].contains("actor=user:1"), "{output}");
    Ok(())
}
