//! `DBMS_OUTPUT` buffer behaviour and bounds.

use anydb_oracle_plsql::{Error, builtin::DbmsOutput};

#[test]
fn disabled_buffer_silently_drops_writes() {
  let mut output = DbmsOutput::new();
  output.put("ignored").expect("put is silent");
  output.put_line("ignored").expect("put_line is silent");
  assert!(!output.is_enabled());
  assert!(output.is_empty());
}

#[test]
fn enable_uses_oracle_default_limit() {
  let mut output = DbmsOutput::new();
  output.enable(None).expect("enable");
  assert!(output.is_enabled());
  assert_eq!(output.limit(), 20_000);
}

#[test]
fn put_line_queues_complete_lines() {
  let mut output = DbmsOutput::new();
  output.enable(None).expect("enable");
  output.put_line("first").expect("first");
  output.put("second").expect("second");
  output.new_line(1).expect("newline");
  assert_eq!(output.get_line().as_deref(), Some("first"));
  assert_eq!(output.get_line().as_deref(), Some("second"));
  assert!(output.get_line().is_none());
}

#[test]
fn get_line_batch_is_bounded_by_request() {
  let mut output = DbmsOutput::new();
  output.enable(None).expect("enable");
  for index in 0..4 {
    output.put_line(&index.to_string()).expect("line");
  }
  let line_li = output.get_line_batch(2);
  assert_eq!(line_li, vec![String::from("0"), String::from("1")]);
  assert_eq!(output.len(), 4);
}

#[test]
fn overflow_reports_oracle_error() {
  let mut output = DbmsOutput::new();
  output.enable(Some(8)).expect("enable");
  let error = output.put_line("12345678").expect_err("overflow");
  match error {
    Error::Builtin { code, message } => {
      assert_eq!(code, 20_000);
      assert!(message.contains("ORU-10027"));
    }
    other => panic!("unexpected error {other:?}"),
  }
  assert!(output.is_empty(), "overflow must not leave a partial line");

  let mut output = DbmsOutput::new();
  output.enable(Some(5)).expect("enable");
  output.put("abcde").expect("fill");
  assert!(output.put_line("").is_err());
  assert_eq!(output.contents(), "abcde");
}

#[test]
fn enable_rejects_invalid_sizes() {
  let mut output = DbmsOutput::new();
  assert!(matches!(
    output.enable(Some(0)),
    Err(Error::Builtin { code: 20_000, .. })
  ));
  assert!(matches!(
    output.enable(Some(1 << 24)),
    Err(Error::Builtin { code: 20_000, .. })
  ));
}

#[test]
fn disable_releases_buffered_text() {
  let mut output = DbmsOutput::new();
  output.enable(None).expect("enable");
  output.put_line("held").expect("line");
  output.disable();
  assert!(output.is_empty());
  output.put_line("dropped").expect("disabled write");
  assert!(output.is_empty());
}
