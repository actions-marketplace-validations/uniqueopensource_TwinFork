//! Inspect source syntax without executing the previous application.
use super::*;
use tree_sitter::{Node, Parser};

fn children(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}
fn nodes(n: Node<'_>) -> Vec<Node<'_>> {
    let mut todo = vec![n];
    let mut out = vec![];
    while let Some(x) = todo.pop() {
        out.push(x);
        todo.extend(children(x).into_iter().rev());
    }
    out
}
fn text(n: Node<'_>, src: &str) -> String {
    src[n.byte_range()].trim().to_string()
}
fn string(n: Node<'_>, src: &str) -> Option<String> {
    if n.kind() != "string" && n.kind() != "template_string" {
        return None;
    }
    let s = text(n, src);
    if s.contains(['\\', '$', '\n']) || s.len() < 2 {
        return None;
    }
    Some(s[1..s.len() - 1].to_owned())
}
fn name(n: Node<'_>, src: &str) -> String {
    string(n, src).unwrap_or_else(|| text(n, src))
}
fn first_string(n: Node<'_>, src: &str) -> Option<String> {
    nodes(n).into_iter().find_map(|v| string(v, src))
}
fn ident(v: &str) -> String {
    format!("\"{}\"", v.replace('"', "\"\""))
}
fn column(out: &mut Vec<Step>, file: &str, table: &str, field: &str, n: Node<'_>) {
    if table.is_empty() || field.is_empty() {
        return;
    }
    out.push(Step {
        kind: "compat".into(),
        file: file.into(),
        line: n.start_position().row as u32 + 1,
        label: format!("{table}.{field}"),
        sql: format!(
            "SELECT t.{} FROM {} AS t LIMIT 0",
            ident(field),
            ident(table)
        ),
        ..Default::default()
    });
}
fn decorator(n: Node<'_>, kind: &str, src: &str) -> bool {
    n.kind() == "decorator"
        && text(n, src)
            .trim_start_matches('@')
            .split('(')
            .next()
            .unwrap_or("")
            .trim()
            == kind
}
fn mapped_arg(n: Node<'_>, src: &str) -> Option<String> {
    for child in nodes(n) {
        if matches!(child.kind(), "pair" | "keyword_argument")
            && child.named_child(0).is_some_and(|k| name(k, src) == "name")
        {
            return child.named_child(1).and_then(|v| string(v, src));
        }
    }
    None
}
pub fn parse(file: &str, src: &str, ext: &str) -> Result<Vec<Step>> {
    let mut parser = Parser::new();
    let lang = match ext {
        "py" => tree_sitter_python::LANGUAGE,
        "prisma" => tree_sitter_prisma_io::LANGUAGE,
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
        _ => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
    };
    parser.set_language(&lang.into())?;
    let tree = parser.parse(src, None).context("Source parser cancelled")?;
    let root = tree.root_node();
    let mut out = vec![];
    let models: BTreeSet<_> = children(root)
        .into_iter()
        .filter(|n| n.kind() == "model_declaration")
        .filter_map(|n| n.named_child(0))
        .map(|n| text(n, src))
        .collect();
    for n in nodes(root) {
        match n.kind() {
            "model_declaration" | "view_declaration" => {
                ensure!(!n.has_error(), "Invalid Prisma model in {file}");
                let body = n.named_child(1).context("Missing Prisma body")?;
                let fields = children(body);
                let table = fields
                    .iter()
                    .find(|f| {
                        f.kind() == "block_attribute_declaration"
                            && text(**f, src).starts_with("@@map(")
                    })
                    .and_then(|f| first_string(*f, src))
                    .unwrap_or_else(|| text(n.named_child(0).unwrap(), src));
                for f in fields
                    .into_iter()
                    .filter(|f| f.kind() == "column_declaration")
                {
                    let ty = text(f.named_child(1).context("Missing Prisma type")?, src);
                    if models.contains(ty.trim_end_matches(['?', '[', ']']))
                        || text(f, src).contains("@ignore")
                    {
                        continue;
                    }
                    let col = children(f)
                        .into_iter()
                        .find(|v| v.kind() == "attribute" && text(*v, src).starts_with("@map("))
                        .and_then(|v| first_string(v, src))
                        .unwrap_or_else(|| text(f.named_child(0).unwrap(), src));
                    column(&mut out, file, &table, &col, f)
                }
            }
            "class_definition" => {
                let Some(body) = n.child_by_field_name("body") else {
                    continue;
                };
                let assignments: Vec<_> = children(body)
                    .into_iter()
                    .filter_map(|v| v.named_child(0))
                    .filter(|v| v.kind() == "assignment")
                    .collect();
                let Some(table) = assignments
                    .iter()
                    .find(|a| {
                        a.child_by_field_name("left")
                            .is_some_and(|v| text(v, src) == "__tablename__")
                    })
                    .and_then(|a| first_string(*a, src))
                else {
                    continue;
                };
                for a in assignments {
                    let Some(v) = a.child_by_field_name("right") else {
                        continue;
                    };
                    let Some(fun) = v.child_by_field_name("function") else {
                        continue;
                    };
                    if !matches!(
                        text(fun, src).rsplit('.').next(),
                        Some("mapped_column" | "Column")
                    ) {
                        continue;
                    }
                    let col = v
                        .child_by_field_name("arguments")
                        .and_then(|args| args.named_child(0))
                        .and_then(|q| string(q, src))
                        .or_else(|| mapped_arg(v, src))
                        .unwrap_or_else(|| text(a.child_by_field_name("left").unwrap(), src));
                    column(&mut out, file, &table, &col, a);
                }
            }
            "call_expression" => {
                if !n.child_by_field_name("function").is_some_and(|f| {
                    matches!(
                        text(f, src).rsplit('.').next(),
                        Some("pgTable" | "sqliteTable" | "mysqlTable")
                    )
                }) {
                    continue;
                }
                let Some(args) = n.child_by_field_name("arguments") else {
                    continue;
                };
                let Some(table) = args.named_child(0).and_then(|v| string(v, src)) else {
                    continue;
                };
                let Some(obj) = args.named_child(1) else {
                    continue;
                };
                for pair in children(obj).into_iter().filter(|v| v.kind() == "pair") {
                    let Some(value) = pair.child_by_field_name("value") else {
                        continue;
                    };
                    let col = nodes(value)
                        .into_iter()
                        .filter(|x| x.kind() == "call_expression")
                        .filter(|x| {
                            x.child_by_field_name("function")
                                .is_some_and(|v| v.kind() == "identifier")
                        })
                        .find_map(|x| {
                            x.child_by_field_name("arguments")
                                .and_then(|a| a.named_child(0))
                                .and_then(|s| string(s, src))
                        })
                        .unwrap_or_else(|| name(pair.named_child(0).unwrap(), src));
                    column(&mut out, file, &table, &col, pair);
                }
            }
            "class_declaration" => {
                let mut decorators = children(n);
                if let Some(parent) = n.parent().filter(|p| p.kind() == "export_statement") {
                    decorators.extend(children(parent))
                }
                let Some(ent) = decorators
                    .into_iter()
                    .find(|d| decorator(*d, "Entity", src))
                else {
                    continue;
                };
                let Some(body) = n.child_by_field_name("body") else {
                    continue;
                };
                let table = mapped_arg(ent, src)
                    .or_else(|| first_string(ent, src))
                    .or_else(|| n.child_by_field_name("name").map(|v| text(v, src)))
                    .context("Missing @Entity name")?;
                for prop in children(body) {
                    let Some(d) = children(prop).into_iter().find(|d| {
                        [
                            "Column",
                            "PrimaryColumn",
                            "PrimaryGeneratedColumn",
                            "CreateDateColumn",
                            "UpdateDateColumn",
                        ]
                        .iter()
                        .any(|k| decorator(*d, k, src))
                    }) else {
                        continue;
                    };
                    let col = mapped_arg(d, src)
                        .or_else(|| prop.child_by_field_name("name").map(|v| name(v, src)))
                        .context("Missing @Column name")?;
                    column(&mut out, file, &table, &col, prop);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}
pub fn sqlc(file: &str, src: &str) -> Result<Vec<Step>> {
    let commands =
        sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::GenericDialect {}, src)
            .with_context(|| format!("Could not parse sqlc queries in {file}"))?;
    let mut named = src
        .lines()
        .enumerate()
        .filter(|(_, s)| s.trim_start().starts_with("-- name:"));
    Ok(commands
        .into_iter()
        .map(|stmt| {
            let (i, label) = named.next().unwrap_or((0, ""));
            Step {
                kind: "compat".into(),
                file: file.into(),
                line: i as u32 + 1,
                label: label.trim().into(),
                sql: stmt.to_string(),
                ..Default::default()
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_names_follow_physical_mapping() {
        for (ext,src) in [
          ("prisma","model Item {\n  amount Int @map(\"balance\")\n  @@map(\"accounts\")\n}"),
          ("ts","const A = pgTable('accounts', { amount: integer('balance').notNull() });"),
          ("ts","@Entity('accounts') export class Account {\n @Column({ name: 'balance' }) amount!: number;\n}"),
          ("py","class Account(Base):\n    __tablename__ = 'accounts'\n    amount: Mapped[int] = mapped_column('balance', Integer)"),
        ]{
            let steps=parse("source",src,ext).unwrap();
            assert_eq!(steps.len(),1,"{src}");
            assert_eq!(steps[0].label,"accounts.balance","{src}");
            let db=runtime::db().unwrap();
            db.execute_batch("CREATE TABLE accounts(balance INT)").unwrap();
            db.prepare(&steps[0].sql).unwrap();
            db.execute_batch("ALTER TABLE accounts DROP COLUMN balance").unwrap_err();
            db.execute_batch("ALTER TABLE accounts RENAME COLUMN balance TO total").unwrap();
            assert!(db.prepare(&steps[0].sql).is_err());
        }
    }
    #[test]
    fn sqlc_statements_preserve_quoted_semicolon() {
        let queries = sqlc(
            "q.sql",
            "-- name: Fetch :one\nSELECT ';' AS label, balance FROM accounts WHERE id=$1;",
        )
        .unwrap();
        assert_eq!(queries.len(), 1);
        assert!(queries[0].sql.contains("';'"));
    }
}
