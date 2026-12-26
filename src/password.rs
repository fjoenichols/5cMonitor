//! What the user may answer when asked for the endpoint's password. Each platform has its own window for it.

pub enum Answer {
    Set { user: String, password: String },
    Remove,
}

pub fn check(user: &str, password: &str, repeat: &str) -> Result<Answer, &'static str> {
    if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
        Err("Enter a user name without a colon.")
    } else if password.is_empty() {
        Err("Enter a password.")
    } else if password != repeat {
        Err("The two passwords are different.")
    } else {
        Ok(Answer::Set { user: user.into(), password: password.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_caught_before_saving() {
        assert!(matches!(check("joe", "a b", "a b"), Ok(Answer::Set { user, password })
            if user == "joe" && password == "a b"));
        for (user, password, repeat) in
            [("", "x", "x"), ("a:b", "x", "x"), ("joe", "", ""), ("joe", "x", "y")]
        {
            assert!(check(user, password, repeat).is_err());
        }
    }
}
