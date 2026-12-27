pub(super) use crate::sop::valid_repo_component;

pub(super) fn github_repo(value: &str) -> Option<&str> {
    let value = value.trim();
    let repo = if let Some((scheme, rest)) = value.split_once("://") {
        let (host, path) = rest.split_once('/')?;
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || !host.eq_ignore_ascii_case("github.com")
        {
            return None;
        }
        let path = path.split(['?', '#']).next()?;
        let path = path.strip_suffix('/').unwrap_or(path);
        path.strip_suffix(".git").unwrap_or(path)
    } else {
        value
    };
    let (owner, name) = repo.split_once('/')?;
    (valid_repo_component(owner) && valid_repo_component(name)).then_some(repo)
}

// Match the single-address syntax of HTML's email input.
pub(super) fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let local_symbols = b".!#$%&'*+/=?^_`{|}~-";
    !local.is_empty()
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || local_symbols.contains(&byte))
        && domain.split('.').all(|label| {
            label.len() <= 63
                && label
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}
