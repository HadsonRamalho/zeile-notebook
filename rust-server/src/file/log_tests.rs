use super::*;

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("zeile_log_{}", uuid::Uuid::new_v4())))
    }

    fn record(&self, code: &str, user_agent: &str) -> String {
        write_log(&self.0, code, "session", "10.0.0.1", user_agent).expect("log");
        let mut records = fs::read_dir(self.0.join("session")).expect("session folder");
        fs::read_to_string(records.next().expect("record").expect("entry").path()).expect("text")
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

#[test]
fn a_usual_record_keeps_the_whole_code() {
    let code = "fn main() { println!(\"olá\"); }\n".repeat(200);
    let record = Root::new().record(&code, "Firefox");

    assert!(record.contains(&code));
    assert!(record.contains("IP: 10.0.0.1\n"));
    assert!(record.contains("USER-AGENT: Firefox\n"));
    assert!(!record.contains("[truncated"));
}

#[test]
fn a_huge_record_is_cut_with_a_note() {
    let code = format!("a{}", "é".repeat(400_000));
    let record = Root::new().record(&code, &"agent".repeat(10_000));

    assert!(record.len() < LOG_CODE_LIMIT + 2048, "{}", record.len());
    assert!(record.contains("[truncated: 800001 bytes received]"));
}
