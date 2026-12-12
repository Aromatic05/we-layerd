#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepotManifestInfo {
    pub depot_id: u32,
    pub manifest_gid: u64,
    pub oslist: Option<String>,
}

/// Extract `depots -> <depot_id> -> manifests -> public -> gid` entries from
/// a Steam PICS AppInfo VDF text buffer.
pub fn parse_public_depot_manifests(vdf: &str) -> Vec<DepotManifestInfo> {
    let tokens = tokenize_vdf(vdf);
    let mut idx = 0;
    let mut out = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut current_depot: Option<u32> = None;
    let mut current_oslist: Option<String> = None;
    let mut current_gid: Option<u64> = None;

    while idx < tokens.len() {
        match &tokens[idx] {
            Token::Str(key) => {
                if idx + 1 < tokens.len() {
                    match &tokens[idx + 1] {
                        Token::LBrace => {
                            let key_lower = key.to_ascii_lowercase();
                            if path.last().map(String::as_str) == Some("depots") {
                                if let Ok(depot_id) = key.parse::<u32>() {
                                    current_depot = Some(depot_id);
                                    current_oslist = None;
                                    current_gid = None;
                                }
                            }
                            path.push(key_lower);
                            idx += 2;
                            continue;
                        }
                        Token::Str(val) => {
                            let key_lower = key.to_ascii_lowercase();
                            if current_depot.is_some() {
                                if path.ends_with(&["manifests".to_string(), "public".to_string()])
                                    && key_lower == "gid"
                                {
                                    if let Ok(gid) = val.parse::<u64>() {
                                        current_gid = Some(gid);
                                    }
                                } else if path.last().map(String::as_str) == Some("config")
                                    && key_lower == "oslist"
                                {
                                    current_oslist = Some(val.clone());
                                }
                            }
                            idx += 2;
                            continue;
                        }
                        Token::RBrace => {
                            idx += 1;
                            continue;
                        }
                    }
                }
                idx += 1;
            }
            Token::RBrace => {
                if let Some(popped) = path.pop() {
                    if path.last().map(String::as_str) == Some("depots")
                        && popped.parse::<u32>().is_ok()
                    {
                        if let (Some(depot_id), Some(manifest_gid)) =
                            (current_depot.take(), current_gid.take())
                        {
                            out.push(DepotManifestInfo {
                                depot_id,
                                manifest_gid,
                                oslist: current_oslist.take(),
                            });
                        } else {
                            current_depot = None;
                            current_oslist = None;
                            current_gid = None;
                        }
                    }
                }
                idx += 1;
            }
            Token::LBrace => {
                idx += 1;
            }
        }
    }

    out
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Str(String),
    LBrace,
    RBrace,
}

fn tokenize_vdf(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&ch) = chars.peek() {
        match ch {
            ' ' | '\t' | '\r' | '\n' | '\0' => {
                chars.next();
            }
            '{' => {
                chars.next();
                tokens.push(Token::LBrace);
            }
            '}' => {
                chars.next();
                tokens.push(Token::RBrace);
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        if let Some(escaped) = chars.next() {
                            s.push(escaped);
                        }
                    } else if c == '"' {
                        break;
                    } else {
                        s.push(c);
                    }
                }
                tokens.push(Token::Str(s));
            }
            '/' => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                if !s.is_empty() {
                    tokens.push(Token::Str(s));
                }
            }
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_public_depots_from_pics_vdf() {
        let vdf = r#"
        "appinfo"
        {
            "appid" "431960"
            "depots"
            {
                "431961"
                {
                    "config"
                    {
                        "oslist" "windows"
                    }
                    "manifests"
                    {
                        "public"
                        {
                            "gid" "1234567890123456789"
                            "size" "987654321"
                        }
                    }
                }
                "431962"
                {
                    "manifests"
                    {
                        "public"
                        {
                            "gid" "2234567890123456789"
                        }
                    }
                }
                "branches"
                {
                    "public"
                    {
                        "buildid" "12345"
                    }
                }
            }
        }
        "#;
        let depots = parse_public_depot_manifests(vdf);
        assert_eq!(
            depots,
            vec![
                DepotManifestInfo {
                    depot_id: 431961,
                    manifest_gid: 1234567890123456789,
                    oslist: Some("windows".into()),
                },
                DepotManifestInfo {
                    depot_id: 431962,
                    manifest_gid: 2234567890123456789,
                    oslist: None,
                },
            ]
        );
    }
}
