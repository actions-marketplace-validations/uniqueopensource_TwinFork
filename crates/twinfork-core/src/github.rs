use super::*;
fn response(status: u16, body: Value) -> Value {
    json!({"status":status,"body":body})
}
fn missing() -> Value {
    response(404, json!({"message":"Not Found"}))
}
pub(crate) fn request(st: &mut State, method: &str, path: &str, key: &str, b: &Value) -> Value {
    let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
    let list = |prefix: &str| {
        let prefix = format!("{prefix}/");
        let mut out: Vec<_> = st
            .records
            .iter()
            .filter(|(k, _)| k.strip_prefix(&prefix).is_some_and(|id| !id.contains('/')))
            .map(|(_, v)| v.clone())
            .collect();
        out.sort_by_key(|v| v["id"].as_u64());
        response(200, json!(out))
    };
    match (method, parts.as_slice()) {
        ("GET", ["repos"]) | ("GET", ["repos", _, _, "issues" | "pulls"]) => list(key),
        ("POST", ["repos", owner, repo, kind @ ("issues" | "pulls")]) => {
            if b["title"].as_str().is_none_or(str::is_empty)
                || (*kind == "pulls" && (!b["head"].is_string() || !b["base"].is_string()))
            {
                return response(422, json!({"message":"Validation Failed"}));
            }
            let project = format!("api.github.com/repos/{owner}/{repo}/");
            let number = st
                .records
                .iter()
                .filter(|(k, _)| k.starts_with(&project))
                .filter_map(|(_, v)| v["number"].as_u64())
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            st.serial += 1;
            let mut row = json!({"id":st.serial,"number":number,"state":"open","comments":0,"title":b["title"],"body":b["body"],"labels":b.get("labels").cloned().unwrap_or(json!([]))});
            if *kind == "pulls" {
                row["merged"] = json!(false);
                row["base"] = json!({"ref":b["base"]});
                row["head"] = json!({"ref":b["head"]});
            }
            st.records.insert(format!("{key}/{number}"), row.clone());
            response(201, row)
        }
        ("GET", ["repos", _, _, "issues" | "pulls", _]) => st
            .records
            .get(key)
            .map_or_else(missing, |v| response(200, v.clone())),
        ("PATCH", ["repos", _, _, "issues" | "pulls", _]) => {
            let Some(row) = st.records.get_mut(key) else {
                return missing();
            };
            if b.get("state").is_some_and(|s| s != "open" && s != "closed")
                || (row["merged"] == true && b["state"] == "open")
            {
                return response(422, json!({"message":"Invalid state"}));
            }
            for field in ["title", "body", "state", "labels", "assignees"] {
                if let Some(v) = b.get(field) {
                    row[field] = v.clone()
                }
            }
            response(200, row.clone())
        }
        ("GET" | "POST", ["repos", _, _, "issues", _, "comments"]) => {
            let parent = key.trim_end_matches("/comments");
            if !st.records.contains_key(parent) {
                return missing();
            }
            if method == "GET" {
                return list(key);
            }
            let Some(text) = b["body"].as_str().filter(|s| !s.is_empty()) else {
                return response(422, json!({"message":"Missing comment body"}));
            };
            st.serial += 1;
            let row =
                json!({"id":st.serial,"body":text,"issue_url":path.trim_end_matches("/comments")});
            let issue = st.records.get_mut(parent).unwrap();
            issue["comments"] = json!(issue["comments"].as_u64().unwrap_or(0).saturating_add(1));
            st.records
                .insert(format!("{key}/{}", st.serial), row.clone());
            response(201, row)
        }
        ("PUT", ["repos", _, _, "pulls", _, "merge"]) => {
            let Some(row) = st.records.get_mut(key.trim_end_matches("/merge")) else {
                return missing();
            };
            if row["state"] != "open" {
                return response(
                    405,
                    json!({"merged":false,"message":"Pull request is closed"}),
                );
            }
            row["state"] = json!("closed");
            row["merged"] = json!(true);
            let sha = digest(row.to_string());
            row["merge_commit_sha"] = json!(&sha[..40]);
            response(200, json!({"merged":true,"sha":row["merge_commit_sha"]}))
        }
        _ => missing(),
    }
}
