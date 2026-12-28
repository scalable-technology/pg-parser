//! Compatibility helpers for the pg_query 6.1.1 raw parse tree.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Write;

use crate::lexer::{tokenize, tokenize_with_comments, Token, TokenKind};
use crate::nodes::{Context, NodeEnum, NodeRef};
use crate::protobuf::{self, Node, ObjectType};
use crate::{parse, Result};

fn node_ref(node: &Node) -> Option<NodeRef<'_>> {
    node.node.as_ref().map(NodeEnum::to_ref)
}

fn roots(tree: &protobuf::ParseResult) -> impl DoubleEndedIterator<Item = NodeRef<'_>> + '_ {
    tree.stmts
        .iter()
        .filter_map(|raw| node_ref(raw.stmt.as_deref()?))
}

// Push one C node pointer or a list of pointers. Typed fields keep their NodeRef tag.
trait ChildNodes {
    fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>));
}

impl ChildNodes for Node {
    fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>)) {
        if let Some(node) = node_ref(self) {
            push(node);
        }
    }
}

impl<T: ChildNodes> ChildNodes for Box<T> {
    fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>)) {
        (**self).visit(push);
    }
}

impl<T: ChildNodes> ChildNodes for Option<T> {
    fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>)) {
        if let Some(node) = self {
            node.visit(push);
        }
    }
}

impl ChildNodes for [Node] {
    fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>)) {
        for child in self {
            child.visit(push);
        }
    }
}

macro_rules! typed_children {
    ($($variant:ident),+ $(,)?) => {
        $(impl ChildNodes for protobuf::$variant {
            fn visit<'a>(&'a self, push: &mut impl FnMut(NodeRef<'a>)) {
                push(NodeRef::$variant(self));
            }
        })+
    };
}

typed_children!(
    Alias,
    CollateClause,
    CreateStmt,
    FuncCall,
    InferClause,
    IntoClause,
    JsonAggConstructor,
    JsonBehavior,
    JsonKeyValue,
    JsonFormat,
    JsonOutput,
    JsonReturning,
    JsonTablePathSpec,
    JsonValueExpr,
    OnConflictClause,
    RangeVar,
    RawStmt,
    SelectStmt,
    TypeName,
    WindowDef,
    WithClause,
);

#[derive(Default)]
pub(crate) struct References<'a> {
    tables: Vec<(String, Context)>,
    functions: Vec<(String, Context)>,
    ctes: BTreeSet<&'a str>,
}

impl References<'_> {
    pub(crate) fn tables(self, context: Option<Context>) -> Vec<String> {
        collect_names(self.tables, context)
    }

    pub(crate) fn functions(self, context: Option<Context>) -> Vec<String> {
        collect_names(self.functions, context)
    }

    pub(crate) fn ctes(self) -> Vec<String> {
        self.ctes.into_iter().map(str::to_owned).collect()
    }
}

fn collect_names(names: Vec<(String, Context)>, context: Option<Context>) -> Vec<String> {
    names
        .into_iter()
        .filter_map(|(name, found)| (context.is_none() || context == Some(found)).then_some(name))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn string_node(node: &Node) -> Option<&str> {
    match &node.node {
        Some(NodeEnum::String(value)) => Some(&value.sval),
        _ => None,
    }
}

fn qualified_name(parts: &[Node]) -> String {
    parts
        .iter()
        .filter_map(string_node)
        .collect::<Vec<_>>()
        .join(".")
}

fn object_name(node: &Node) -> Option<&str> {
    match node.node.as_ref()? {
        NodeEnum::ObjectWithArgs(args) => args.objname.first().and_then(string_node),
        _ => None,
    }
}

pub(crate) fn references(tree: &protobuf::ParseResult) -> References<'_> {
    let mut result = References::default();
    let mut queue = VecDeque::new();
    for root in roots(tree) {
        queue.push_back((root, Context::None));
        while let Some((node, context)) = queue.pop_front() {
            match node {
                NodeRef::CommonTableExpr(cte) => {
                    result.ctes.insert(&cte.ctename);
                }
                NodeRef::RangeVar(range) => {
                    let table = if range.schemaname.is_empty() {
                        range.relname.clone()
                    } else {
                        format!("{}.{}", range.schemaname, range.relname)
                    };
                    if !result.ctes.contains(table.as_str()) {
                        result.tables.push((table, context));
                    }
                }
                NodeRef::FuncCall(call) => {
                    result
                        .functions
                        .push((qualified_name(&call.funcname), Context::Call));
                }
                NodeRef::CreateFunctionStmt(stmt) => {
                    if let Some(name) = stmt.funcname.first().and_then(string_node) {
                        result.functions.push((name.to_owned(), Context::DDL));
                    }
                }
                NodeRef::RenameStmt(stmt)
                    if stmt.rename_type == ObjectType::ObjectFunction as i32 =>
                {
                    if let Some(name) = stmt.object.as_deref().and_then(object_name) {
                        result.functions.push((name.to_owned(), Context::DDL));
                        result.functions.push((stmt.newname.clone(), Context::DDL));
                    }
                }
                NodeRef::DropStmt(stmt) => extract_drop(stmt, &mut result),
                _ => {}
            }
            push_reference_children(node, context, &mut queue);
        }
    }
    result
}

fn extract_drop(stmt: &protobuf::DropStmt, result: &mut References<'_>) {
    match ObjectType::try_from(stmt.remove_type) {
        Ok(ObjectType::ObjectTable | ObjectType::ObjectRule | ObjectType::ObjectTrigger) => {
            for object in &stmt.objects {
                if let Some(NodeEnum::List(list)) = &object.node {
                    let mut parts = list.items.as_slice();
                    if stmt.remove_type != ObjectType::ObjectTable as i32 {
                        let Some((_, table)) = parts.split_last() else {
                            continue;
                        };
                        parts = table;
                    }
                    result.tables.push((qualified_name(parts), Context::DDL));
                }
            }
        }
        Ok(ObjectType::ObjectFunction) => {
            if let Some(name) = stmt.objects.first().and_then(object_name) {
                result.functions.push((name.to_owned(), Context::DDL));
            }
        }
        _ => {}
    }
}

// This is the subset and order of pg_query_rs's NodeEnum::nodes. Its CTE name
// suppression depends on breadth-first visitation, including across statements.
fn push_reference_children<'a>(
    node: NodeRef<'a>,
    context: Context,
    queue: &mut VecDeque<(NodeRef<'a>, Context)>,
) {
    use Context::{Call, Select, DDL, DML};
    macro_rules! children {
        ($context:expr; $($field:expr),+ $(,)?) => {
            $($field.visit(&mut |child| queue.push_back((child, $context)));)+
        };
    }
    macro_rules! ctes {
        ($context:expr, $with:expr) => {
            if let Some(with) = &$with {
                children!($context; with.ctes);
            }
        };
    }
    match node {
        NodeRef::SelectStmt(s) => {
            use protobuf::SetOperation::*;
            children!(Select; s.target_list, s.where_clause, s.sort_clause, s.group_clause, s.having_clause);
            ctes!(Select, s.with_clause);
            match protobuf::SetOperation::try_from(s.op) {
                Ok(SetopNone) => {
                    children!(Select; s.from_clause);
                }
                Ok(SetopUnion | SetopExcept | SetopIntersect) => {
                    children!(Select; s.larg, s.rarg);
                }
                _ => {}
            }
        }
        NodeRef::InsertStmt(s) => {
            children!(DML; s.select_stmt, s.relation);
            ctes!(DML, s.with_clause);
            children!(DML; s.on_conflict_clause);
        }
        NodeRef::UpdateStmt(s) => {
            children!(DML; s.target_list, s.where_clause);
            children!(Select; s.from_clause);
            children!(DML; s.relation);
            ctes!(DML, s.with_clause);
        }
        NodeRef::DeleteStmt(s) => {
            children!(DML; s.where_clause, s.relation);
            ctes!(DML, s.with_clause);
            children!(Select; s.using_clause);
        }
        NodeRef::MergeStmt(s) => {
            children!(DML; s.relation);
            ctes!(DML, s.with_clause);
            children!(Select; s.source_relation);
            children!(DML; s.merge_when_clauses);
            children!(Select; s.join_condition);
        }
        NodeRef::CopyStmt(s) => {
            children!(DML; s.query, s.relation);
        }
        NodeRef::CallStmt(s) => {
            children!(Call; s.funccall);
        }
        NodeRef::AlterTableStmt(s) => {
            children!(DDL; s.relation);
        }
        NodeRef::CreateStmt(s) => {
            children!(DDL; s.relation);
        }
        NodeRef::CreateTableAsStmt(s) => {
            children!(DDL; s.query);
            if let Some(into) = &s.into {
                children!(DDL; into.rel);
            }
        }
        NodeRef::TruncateStmt(s) => {
            children!(DDL; s.relations);
        }
        NodeRef::ViewStmt(s) => {
            children!(DDL; s.query, s.view);
        }
        NodeRef::IndexStmt(s) => {
            children!(DDL; s.relation);
            for param in &s.index_params {
                if let Some(NodeEnum::IndexElem(index)) = &param.node {
                    children!(DDL; index.expr);
                }
            }
            children!(DDL; s.where_clause);
        }
        NodeRef::CreateTrigStmt(s) => {
            children!(DDL; s.relation);
        }
        NodeRef::RuleStmt(s) => {
            children!(DDL; s.relation);
        }
        NodeRef::VacuumStmt(s) => {
            for rel in &s.rels {
                if let Some(NodeEnum::VacuumRelation(rel)) = &rel.node {
                    children!(DDL; rel.relation);
                }
            }
        }
        NodeRef::RefreshMatViewStmt(s) => {
            children!(DDL; s.relation);
        }
        NodeRef::GrantStmt(s) if s.objtype == ObjectType::ObjectTable as i32 => {
            children!(DDL; s.objects);
        }
        NodeRef::LockStmt(s) => {
            children!(DDL; s.relations);
        }
        NodeRef::ExplainStmt(s) => {
            children!(context; s.query);
        }
        NodeRef::CommonTableExpr(s) => {
            children!(context; s.ctequery);
        }
        NodeRef::AExpr(s) => {
            children!(context; s.lexpr, s.rexpr);
        }
        NodeRef::BoolExpr(s) => {
            children!(context; s.args);
        }
        NodeRef::BooleanTest(s) => {
            children!(context; s.arg);
        }
        NodeRef::CoalesceExpr(s) => {
            children!(context; s.args);
        }
        NodeRef::MinMaxExpr(s) => {
            children!(context; s.args);
        }
        NodeRef::NullTest(s) => {
            children!(context; s.arg);
        }
        NodeRef::ResTarget(s) => {
            children!(context; s.val);
        }
        NodeRef::SubLink(s) => {
            children!(context; s.subselect);
        }
        NodeRef::FuncCall(s) => {
            children!(context; s.args);
        }
        NodeRef::CaseExpr(s) => {
            children!(context; s.args, s.defresult);
        }
        NodeRef::CaseWhen(s) => {
            children!(context; s.expr, s.result);
        }
        NodeRef::SortBy(s) => {
            children!(context; s.node);
        }
        NodeRef::TypeCast(s) => {
            children!(context; s.arg);
        }
        NodeRef::List(s) => {
            children!(context; s.items);
        }
        NodeRef::JoinExpr(s) => {
            children!(context; s.larg, s.rarg, s.quals);
        }
        NodeRef::RowExpr(s) => {
            children!(context; s.args);
        }
        NodeRef::RangeSubselect(s) => {
            children!(context; s.subquery);
        }
        NodeRef::RangeFunction(s) => {
            children!(context; s.functions);
        }
        _ => {}
    }
}

/// Replace constants with parameter references as pg_query 6.1.1 does.
///
/// Existing parameters keep their original spelling. New parameters start
/// after the highest parameter number in the walked tree. The rest of the
/// input keeps its spelling and layout.
///
/// # Errors
///
/// Returns a parse error if the input cannot be parsed by this crate, or
/// [`crate::Error::Unsupported`] if a new parameter would exceed the signed
/// 32-bit range of PostgreSQL parameter numbers.
///
/// ```
/// let sql = "SELECT * FROM items WHERE id = $4 AND active = true";
/// assert_eq!(pg_parser::normalize(sql)?, "SELECT * FROM items WHERE id = $4 AND active = $5");
/// # Ok::<(), pg_parser::Error>(())
/// ```
pub fn normalize(sql: &str) -> Result<String> {
    let parsed = parse(sql)?;
    let mut state = Normalizer::new(sql);
    state.walk(&parsed.protobuf);
    if state.locations.is_empty() {
        return Ok(sql.to_owned());
    }
    state.rewrite(tokenize_with_comments(sql)?)
}

type GroupMatches = HashMap<u64, VecDeque<Vec<i32>>>;

enum NormalizeStep<'a> {
    Walk(NodeRef<'a>),
    Target(NodeRef<'a>, Option<usize>),
    FinishTarget(Option<(usize, NodeRef<'a>)>),
    Group(NodeRef<'a>, usize),
    FinishGroup(usize, Vec<i32>),
    FinishSelect,
}

struct Normalizer<'a> {
    sql: &'a str,
    locations: Vec<(usize, i32)>,
    quote_offsets: std::cell::OnceCell<Vec<usize>>,
    next_param: i32,
    highest_external: i32,
    capture: Option<Vec<i32>>,
    group_matches: Vec<GroupMatches>,
}

impl<'a> Normalizer<'a> {
    fn new(sql: &'a str) -> Self {
        Self {
            sql,
            locations: Vec::new(),
            quote_offsets: std::cell::OnceCell::new(),
            next_param: 1,
            highest_external: 0,
            capture: None,
            group_matches: Vec::new(),
        }
    }

    fn record(&mut self, location: usize) {
        let param = -self.next_param;
        self.next_param += 1;
        self.locations.push((location, param));
        if let Some(capture) = &mut self.capture {
            capture.push(param);
        }
    }

    fn record_option(&mut self, option: &protobuf::DefElem) {
        let Some(argument) = option.arg.as_deref().and_then(node_ref) else {
            return;
        };
        let quoted = match argument {
            NodeRef::String(_) => true,
            NodeRef::List(list) => matches!(&list.items[..], [item] if string_node(item).is_some()),
            _ => false,
        };
        if let (true, Ok(start)) = (quoted, usize::try_from(option.location)) {
            // The C walker searches raw bytes from the option's location, even
            // through intervening comments and options without a string value.
            let offsets = self.quote_offsets.get_or_init(|| {
                self.sql
                    .bytes()
                    .enumerate()
                    .filter_map(|(i, byte)| matches!(byte, b'\'' | b'$').then_some(i))
                    .collect()
            });
            if let Some(&location) = offsets.get(offsets.partition_point(|&i| i < start)) {
                self.record(location);
            }
        }
    }

    fn record_connection(&mut self, connection: &str) {
        if let Some(location) = self.sql.find(connection).and_then(|i| i.checked_sub(1)) {
            self.record(location);
        }
    }

    fn walk(&mut self, tree: &protobuf::ParseResult) {
        use NormalizeStep::*;
        let mut work: Vec<_> = roots(tree).rev().map(Walk).collect();
        while let Some(step) = work.pop() {
            match step {
                Walk(NodeRef::AConst(value)) => {
                    if let Ok(location) = usize::try_from(value.location) {
                        self.record(location);
                    }
                }
                Walk(NodeRef::ParamRef(param)) => {
                    self.highest_external = self.highest_external.max(param.number);
                    if let Some(capture) = &mut self.capture {
                        capture.push(param.number);
                    }
                }
                Walk(NodeRef::SelectStmt(select)) => self.select(select, &mut work),
                Walk(NodeRef::CreateSubscriptionStmt(stmt)) => {
                    self.record_connection(&stmt.conninfo)
                }
                Walk(NodeRef::AlterSubscriptionStmt(stmt)) => {
                    self.record_connection(&stmt.conninfo)
                }
                Walk(node) => {
                    if let NodeRef::DefElem(option) = node {
                        self.record_option(option);
                    }
                    let start = work.len();
                    visit_normalization_children(node, &mut |child| work.push(Walk(child)));
                    work[start..].reverse();
                }
                Target(target, group) => {
                    let value = match (group, target) {
                        (Some(group), NodeRef::ResTarget(target)) => target
                            .val
                            .as_deref()
                            .and_then(node_ref)
                            .map(|value| (group, value)),
                        _ => None,
                    };
                    self.capture = value.map(|_| Vec::new());
                    work.push(FinishTarget(value));
                    work.push(Walk(target));
                }
                FinishTarget(value) => {
                    let captured = self.capture.take().unwrap_or_default();
                    if let Some((group, value)) = value {
                        self.group_matches[group]
                            .entry(fingerprint_node(value))
                            .or_default()
                            .push_back(captured);
                    }
                }
                Group(node, group) => {
                    if let Some(params) = self.group_matches[group]
                        .get_mut(&fingerprint_node(node))
                        .and_then(VecDeque::pop_front)
                    {
                        work.push(FinishGroup(self.locations.len(), params));
                    }
                    work.push(Walk(node));
                }
                FinishGroup(start, params) => {
                    let replacements = &mut self.locations[start..];
                    if replacements.len() == params.len() {
                        self.next_param -= params.len() as i32;
                        for ((_, param), matched) in replacements.iter_mut().zip(params) {
                            *param = matched;
                        }
                    }
                }
                FinishSelect => {
                    self.group_matches.pop();
                }
            }
        }
    }

    fn select<'tree>(
        &mut self,
        s: &'tree protobuf::SelectStmt,
        work: &mut Vec<NormalizeStep<'tree>>,
    ) {
        use NormalizeStep::*;
        let start = work.len();
        let groups = s
            .group_clause
            .iter()
            .filter_map(node_ref)
            .filter(|&n| !integer_constant(n));
        let group = groups.clone().next().map(|_| {
            let index = self.group_matches.len();
            self.group_matches.push(HashMap::new());
            index
        });
        s.distinct_clause.visit(&mut |node| work.push(Walk(node)));
        s.into_clause.visit(&mut |node| work.push(Walk(node)));
        s.target_list
            .visit(&mut |node| work.push(Target(node, group)));
        s.from_clause.visit(&mut |node| work.push(Walk(node)));
        s.where_clause.visit(&mut |node| work.push(Walk(node)));
        if let Some(index) = group {
            work.extend(groups.map(|node| Group(node, index)));
            work.push(FinishSelect);
        }
        for sort in s.sort_clause.iter().filter_map(node_ref) {
            if !matches!(sort, NodeRef::SortBy(by)
                if by.node.as_deref().and_then(node_ref).is_some_and(integer_constant))
            {
                work.push(Walk(sort));
            }
        }
        let mut push = |node| work.push(Walk(node));
        s.having_clause.visit(&mut push);
        s.window_clause.visit(&mut push);
        s.values_lists.visit(&mut push);
        s.limit_offset.visit(&mut push);
        s.limit_count.visit(&mut push);
        s.locking_clause.visit(&mut push);
        s.with_clause.visit(&mut push);
        s.larg.visit(&mut push);
        s.rarg.visit(&mut push);
        work[start..].reverse();
    }

    fn rewrite(mut self, tokens: Vec<Token>) -> Result<String> {
        reference_sort(&mut self.locations, |&(location, _)| location);
        self.locations.dedup_by_key(|entry| entry.0);
        let mut out = Vec::with_capacity(self.sql.len());
        let input = self.sql.as_bytes();
        let mut tokens = tokens.into_iter();
        let mut copied = 0;
        for (location, id) in self.locations {
            let Some(mut token) = tokens.find(|token| token.span.start >= location) else {
                break;
            };
            if input.get(location) == Some(&b'-') {
                let Some(next) = tokens.next() else { break };
                token = next;
            }
            let Some(prefix) = input.get(copied..location) else {
                continue;
            };
            out.extend_from_slice(prefix);
            let param = if id < 0 {
                self.highest_external
                    .checked_sub(id)
                    .ok_or_else(|| crate::Error::Unsupported {
                        feature:
                            "normalized parameter number exceeds PostgreSQL's signed 32-bit range"
                                .into(),
                        offset: location,
                    })?
            } else {
                id
            };
            let _ = write!(out, "${param}");
            copied = token.span.end;
        }
        out.extend_from_slice(&input[copied..]);
        // The connection-string search can place a replacement one byte
        // before a match, even in the middle of a UTF-8 character.
        Ok(String::from_utf8(out)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
    }
}

fn integer_constant(node: NodeRef<'_>) -> bool {
    matches!(node, NodeRef::AConst(value) if matches!(value.val, Some(protobuf::a_const::Val::Ival(_))))
}

// The default C walker reports unknown node types to the caller, which
// treats them as leaves. The order here is significant for parameter IDs.
fn visit_normalization_children<'a>(node: NodeRef<'a>, push: &mut impl FnMut(NodeRef<'a>)) {
    macro_rules! visit {
        ($($field:expr),+ $(,)?) => {{ $($field.visit(push);)+ }};
    }
    match node {
        NodeRef::DefElem(n) => visit!(n.arg),
        NodeRef::VariableSetStmt(n) => visit!(n.args),
        NodeRef::CopyStmt(n) => visit!(n.query),
        NodeRef::ExplainStmt(n) => visit!(n.query),
        NodeRef::CreateRoleStmt(n) => visit!(n.options),
        NodeRef::AlterRoleStmt(n) => visit!(n.options),
        NodeRef::DeclareCursorStmt(n) => visit!(n.query),
        NodeRef::CreateFunctionStmt(n) => visit!(n.options),
        NodeRef::DoStmt(n) => visit!(n.args),
        NodeRef::CreateUserMappingStmt(n) => visit!(n.options),
        NodeRef::AlterUserMappingStmt(n) => visit!(n.options),
        NodeRef::List(n) => visit!(n.items),
        NodeRef::RangeVar(n) => visit!(n.alias),
        NodeRef::GroupingFunc(n) => visit!(n.args),
        NodeRef::SubLink(n) => visit!(n.testexpr, n.subselect),
        NodeRef::CaseExpr(n) => visit!(n.arg, n.args, n.defresult),
        NodeRef::CaseWhen(n) => visit!(n.expr, n.result),
        NodeRef::RowExpr(n) => visit!(n.args),
        NodeRef::CoalesceExpr(n) => visit!(n.args),
        NodeRef::MinMaxExpr(n) => visit!(n.args),
        NodeRef::XmlExpr(n) => visit!(n.named_args, n.args),
        NodeRef::JsonReturning(n) => visit!(n.format),
        NodeRef::JsonValueExpr(n) => visit!(n.raw_expr, n.formatted_expr, n.format),
        NodeRef::JsonParseExpr(n) => visit!(n.expr, n.output),
        NodeRef::JsonScalarExpr(n) => visit!(n.expr, n.output),
        NodeRef::JsonSerializeExpr(n) => visit!(n.expr, n.output),
        NodeRef::JsonConstructorExpr(n) => visit!(n.args, n.func, n.coercion, n.returning),
        NodeRef::JsonIsPredicate(n) => visit!(n.expr),
        NodeRef::JsonArgument(n) => visit!(n.val),
        NodeRef::JsonFuncExpr(n) => visit!(
            n.context_item,
            n.pathspec,
            n.passing,
            n.output,
            n.on_empty,
            n.on_error
        ),
        NodeRef::JsonBehavior(n) => visit!(n.expr),
        NodeRef::JsonTable(n) => {
            visit!(n.context_item, n.pathspec, n.passing, n.columns, n.on_error)
        }
        NodeRef::JsonTableColumn(n) => visit!(n.type_name, n.on_empty, n.on_error, n.columns),
        NodeRef::JsonTablePathSpec(n) => visit!(n.string),
        NodeRef::NullTest(n) => visit!(n.arg),
        NodeRef::BooleanTest(n) => visit!(n.arg),
        NodeRef::JoinExpr(n) => visit!(n.larg, n.rarg, n.quals, n.alias),
        NodeRef::IntoClause(n) => visit!(n.rel, n.view_query),
        NodeRef::InsertStmt(n) => visit!(
            n.relation,
            n.cols,
            n.select_stmt,
            n.on_conflict_clause,
            n.returning_list,
            n.with_clause
        ),
        NodeRef::DeleteStmt(n) => visit!(
            n.relation,
            n.using_clause,
            n.where_clause,
            n.returning_list,
            n.with_clause
        ),
        NodeRef::UpdateStmt(n) => visit!(
            n.relation,
            n.target_list,
            n.where_clause,
            n.from_clause,
            n.returning_list,
            n.with_clause
        ),
        NodeRef::MergeStmt(n) => visit!(
            n.relation,
            n.source_relation,
            n.join_condition,
            n.merge_when_clauses,
            n.returning_list,
            n.with_clause
        ),
        NodeRef::MergeWhenClause(n) => visit!(n.condition, n.target_list, n.values),
        NodeRef::PlassignStmt(n) => visit!(n.indirection, n.val),
        NodeRef::AExpr(n) => visit!(n.lexpr, n.rexpr),
        NodeRef::BoolExpr(n) => visit!(n.args),
        NodeRef::FuncCall(n) => visit!(n.args, n.agg_order, n.agg_filter, n.over),
        NodeRef::NamedArgExpr(n) => visit!(n.arg),
        NodeRef::AIndices(n) => visit!(n.lidx, n.uidx),
        NodeRef::AIndirection(n) => visit!(n.arg, n.indirection),
        NodeRef::AArrayExpr(n) => visit!(n.elements),
        NodeRef::ResTarget(n) => visit!(n.indirection, n.val),
        NodeRef::MultiAssignRef(n) => visit!(n.source),
        NodeRef::TypeCast(n) => visit!(n.arg),
        NodeRef::CollateClause(n) => visit!(n.arg),
        NodeRef::SortBy(n) => visit!(n.node),
        NodeRef::WindowDef(n) => visit!(
            n.partition_clause,
            n.order_clause,
            n.start_offset,
            n.end_offset
        ),
        NodeRef::RangeSubselect(n) => visit!(n.subquery, n.alias),
        NodeRef::RangeFunction(n) => visit!(n.functions, n.alias, n.coldeflist),
        NodeRef::RangeTableSample(n) => visit!(n.relation, n.args, n.repeatable),
        NodeRef::RangeTableFunc(n) => {
            visit!(n.docexpr, n.rowexpr, n.namespaces, n.columns, n.alias)
        }
        NodeRef::RangeTableFuncCol(n) => visit!(n.colexpr, n.coldefexpr),
        NodeRef::ColumnDef(n) => visit!(n.type_name, n.raw_default, n.coll_clause),
        NodeRef::IndexElem(n) => visit!(n.expr),
        NodeRef::GroupingSet(n) => visit!(n.content),
        NodeRef::LockingClause(n) => visit!(n.locked_rels),
        NodeRef::XmlSerialize(n) => visit!(n.expr, n.type_name),
        NodeRef::WithClause(n) => visit!(n.ctes),
        NodeRef::InferClause(n) => visit!(n.index_elems, n.where_clause),
        NodeRef::OnConflictClause(n) => visit!(n.infer, n.target_list, n.where_clause),
        NodeRef::CommonTableExpr(n) => visit!(n.ctequery),
        NodeRef::JsonOutput(n) => visit!(n.type_name, n.returning),
        NodeRef::JsonKeyValue(n) => visit!(n.key, n.value),
        NodeRef::JsonObjectConstructor(n) => visit!(n.output, n.exprs),
        NodeRef::JsonArrayConstructor(n) => visit!(n.output, n.exprs),
        NodeRef::JsonAggConstructor(n) => visit!(n.output, n.agg_order, n.agg_filter, n.over),
        NodeRef::JsonObjectAgg(n) => visit!(n.constructor, n.arg),
        NodeRef::JsonArrayAgg(n) => visit!(n.constructor, n.arg),
        NodeRef::JsonArrayQueryConstructor(n) => visit!(n.output, n.query),
        _ => {}
    }
}

/// The numeric and lowercase hexadecimal representations of a SQL fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    /// The raw 64-bit fingerprint.
    pub value: u64,
    /// The same value as 16 lowercase hexadecimal digits.
    pub hex: String,
}

/// Fingerprint a SQL parse tree using libpg_query's version 3 format.
///
/// The format uses seeded XXH3 and omits source positions, scalar expression
/// literals and parameter numbers. The generic node walk stops at depth 100.
/// Some utility fields retain literal values.
///
/// # Errors
///
/// Returns a parse error if the input cannot be parsed by this crate.
///
/// ```
/// let fp = pg_parser::fingerprint("SELECT * FROM contacts WHERE name='Paul'")?;
/// assert_eq!(fp.hex, "0e2581a461ece536");
/// # Ok::<(), pg_parser::Error>(())
/// ```
pub fn fingerprint(sql: &str) -> Result<Fingerprint> {
    let parsed = parse(sql)?;
    let mut empty_strings = EmptyStrings::new();
    let jobs = parsed
        .protobuf
        .stmts
        .iter()
        .rev()
        .map(|raw| {
            record_statement_empty_strings(sql, raw, &mut empty_strings);
            FingerprintJob::Visit(
                FingerprintInput::Node(NodeRef::RawStmt(raw)),
                FingerprintScope {
                    depth: 1, // The C parser has an implicit List at depth zero.
                    ..FingerprintScope::default()
                },
            )
        })
        .collect();
    let value = fingerprint_jobs(jobs, &empty_strings);
    Ok(Fingerprint {
        value,
        hex: format!("{value:016x}"),
    })
}

fn fingerprint_node(node: NodeRef<'_>) -> u64 {
    fingerprint_jobs(
        vec![FingerprintJob::Visit(
            FingerprintInput::Node(node),
            FingerprintScope::default(),
        )],
        &EmptyStrings::new(),
    )
}

const FINGERPRINT_DEPTH: usize = 100;

// Keyed by each statement's AST node so siblings keep independent presence.
type EmptyStrings = HashMap<*const Node, [&'static str; 2]>;

#[derive(Clone, Copy, Default)]
struct FingerprintScope {
    depth: usize,
    field: &'static str,
    parent_select: bool,
    empty_fields: [&'static str; 2],
}

impl FingerprintScope {
    fn for_node(self, node: &Node, empty_strings: &EmptyStrings) -> Self {
        Self {
            empty_fields: empty_strings
                .get(&std::ptr::from_ref(node))
                .copied()
                .unwrap_or_default(),
            ..self
        }
    }
}

#[derive(Clone, Copy)]
enum FingerprintInput<'a> {
    Node(NodeRef<'a>),
    // The C field functions omit the tag and bypass the generic depth check.
    Fields(NodeRef<'a>),
    List(&'a [Node]),
}

enum FingerprintJob<'a> {
    Visit(FingerprintInput<'a>, FingerprintScope),
    BeginField(FingerprintInput<'a>, FingerprintScope, bool),
    EndField,
    Text(&'static str, &'a str),
    Bool(&'static str, bool),
    Number(&'static str, i64),
    Float(&'static str, f64),
    Unsigned(&'static str, u64),
    Relation(&'a str),
    SortItem(&'a [Node], FingerprintScope, usize),
    EndItem(&'a [Node], FingerprintScope, usize),
}

fn ordered_items<'a>(
    items: impl DoubleEndedIterator<Item = &'a Node>,
    scope: FingerprintScope,
    empty_strings: &EmptyStrings,
    work: &mut Vec<FingerprintJob<'a>>,
) {
    let item_scope = FingerprintScope {
        depth: scope.depth + 1,
        ..scope
    };
    work.extend(items.rev().filter_map(|item| {
        Some(FingerprintJob::Visit(
            FingerprintInput::Node(node_ref(item)?),
            item_scope.for_node(item, empty_strings),
        ))
    }));
}

fn fingerprint_jobs(mut work: Vec<FingerprintJob<'_>>, empty_strings: &EmptyStrings) -> u64 {
    use FingerprintInput::*;
    use FingerprintJob::*;

    let mut hash = Xxh3::new();
    let mut checkpoints = Vec::new();
    let mut sorting = Vec::new();
    let mut sorted: HashMap<*const protobuf::Node, Vec<usize>> = HashMap::new();
    while let Some(job) = work.pop() {
        match job {
            Visit(Node(node), scope) if scope.depth < FINGERPRINT_DEPTH => match node {
                NodeRef::List(list) => work.push(Visit(List(&list.items), scope)),
                NodeRef::Alias(_) | NodeRef::AConst(_) | NodeRef::ParamRef(_) => {}
                NodeRef::TypeCast(cast)
                    if matches!(
                        cast.arg.as_deref().and_then(node_ref),
                        Some(NodeRef::AConst(_) | NodeRef::ParamRef(_))
                    ) => {}
                _ => fingerprint_fields(node, scope, true, empty_strings, &mut work),
            },
            Visit(Fields(node), scope) => {
                fingerprint_fields(node, scope, false, empty_strings, &mut work);
            }
            Visit(List(nodes), scope) if scope.depth < FINGERPRINT_DEPTH && !nodes.is_empty() => {
                if matches!(
                    scope.field,
                    "fromClause" | "targetList" | "cols" | "rexpr" | "valuesLists" | "args"
                ) {
                    if let Some(order) = sorted.get(&nodes.as_ptr()) {
                        ordered_items(
                            order.iter().map(|&i| &nodes[i]),
                            scope,
                            empty_strings,
                            &mut work,
                        );
                    } else {
                        sorting.push(Vec::with_capacity(nodes.len()));
                        work.push(SortItem(nodes, scope, 0));
                    }
                } else {
                    ordered_items(nodes.iter(), scope, empty_strings, &mut work);
                }
            }
            Visit(..) => {}
            BeginField(value, scope, preserve_empty) => {
                let before = hash.clone();
                hash.update(scope.field.as_bytes());
                if !preserve_empty {
                    checkpoints.push((before, hash.digest()));
                    work.push(EndField);
                }
                work.push(Visit(value, scope));
            }
            EndField => {
                // Children only evaluate complete jobs, so the corresponding
                // checkpoint is always at the top when this field ends.
                if let Some((before, prefix)) = checkpoints.pop() {
                    if prefix == hash.digest() {
                        hash = before;
                    }
                }
            }
            Text(field, value) => {
                hash.update(field.as_bytes());
                hash.update(value.as_bytes());
            }
            Bool(field, value) => {
                hash.update(field.as_bytes());
                hash.update(if value { b"true" } else { b"false" });
            }
            Number(field, value) => {
                hash.update(field.as_bytes());
                hash.update(value.to_string().as_bytes());
            }
            Unsigned(field, value) => {
                hash.update(field.as_bytes());
                hash.update(value.to_string().as_bytes());
            }
            Float(field, value) => {
                hash.update(field.as_bytes());
                hash.update(format!("{value:.6}").as_bytes());
            }
            Relation(value) => {
                hash.update(b"relname");
                // Ignore runs of two or more ASCII digits in relation names.
                let bytes = value.as_bytes();
                for (i, &byte) in bytes.iter().enumerate() {
                    let follows_digit = i > 0 && bytes[i - 1].is_ascii_digit();
                    let precedes_digit = bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
                    if !(byte.is_ascii_digit() && (follows_digit || precedes_digit)) {
                        hash.update(&[byte]);
                    }
                }
            }
            SortItem(nodes, scope, i) => {
                if let Some(item) = nodes.get(i) {
                    checkpoints.push((std::mem::replace(&mut hash, Xxh3::new()), 0));
                    work.push(EndItem(nodes, scope, i));
                    ordered_items(std::iter::once(item), scope, empty_strings, &mut work);
                } else if let Some(mut items) = sorting.pop() {
                    reference_sort(&mut items, |&(digest, _)| digest);
                    items.dedup_by_key(|entry| entry.0);
                    let order: Vec<_> = items.into_iter().map(|(_, index)| index).collect();
                    ordered_items(
                        order.iter().map(|&i| &nodes[i]),
                        scope,
                        empty_strings,
                        &mut work,
                    );
                    sorted.insert(nodes.as_ptr(), order);
                }
            }
            EndItem(nodes, scope, i) => {
                if let Some(items) = sorting.last_mut() {
                    items.push((hash.digest(), i));
                }
                if let Some((outer, _)) = checkpoints.pop() {
                    hash = outer;
                }
                work.push(SortItem(nodes, scope, i + 1));
            }
        }
    }
    hash.digest()
}

// Scalar XXH3_64bits with libpg_query's fingerprint seed. Adapted from xxhash.h.
// Copyright (C) 2012-2020 Yann Collet
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// * Redistributions of source code must retain the above copyright notice,
//   this list of conditions and the following disclaimer.
// * Redistributions in binary form must reproduce the above copyright notice,
//   this list of conditions and the following disclaimer in the documentation
//   and/or other materials provided with the distribution.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

const SEED: u64 = 3;
const PRIME1: u64 = 0x9e37_79b1_85eb_ca87;
const PRIME2: u64 = 0xc2b2_ae3d_27d4_eb4f;
const PRIME3: u64 = 0x1656_67b1_9e37_79f9;
const PRIME4: u64 = 0x85eb_ca77_c2b2_ae63;
const PRIME5: u64 = 0x27d4_eb2f_1656_67c5;
const PRIME32_1: u64 = 0x9e37_79b1;
const PRIME32_2: u64 = 0x85eb_ca77;
const PRIME32_3: u64 = 0xc2b2_ae3d;
const SECRET: [u8; 192] = [
    0xb8, 0xfe, 0x6c, 0x39, 0x23, 0xa4, 0x4b, 0xbe, 0x7c, 0x01, 0x81, 0x2c, 0xf7, 0x21, 0xad, 0x1c,
    0xde, 0xd4, 0x6d, 0xe9, 0x83, 0x90, 0x97, 0xdb, 0x72, 0x40, 0xa4, 0xa4, 0xb7, 0xb3, 0x67, 0x1f,
    0xcb, 0x79, 0xe6, 0x4e, 0xcc, 0xc0, 0xe5, 0x78, 0x82, 0x5a, 0xd0, 0x7d, 0xcc, 0xff, 0x72, 0x21,
    0xb8, 0x08, 0x46, 0x74, 0xf7, 0x43, 0x24, 0x8e, 0xe0, 0x35, 0x90, 0xe6, 0x81, 0x3a, 0x26, 0x4c,
    0x3c, 0x28, 0x52, 0xbb, 0x91, 0xc3, 0x00, 0xcb, 0x88, 0xd0, 0x65, 0x8b, 0x1b, 0x53, 0x2e, 0xa3,
    0x71, 0x64, 0x48, 0x97, 0xa2, 0x0d, 0xf9, 0x4e, 0x38, 0x19, 0xef, 0x46, 0xa9, 0xde, 0xac, 0xd8,
    0xa8, 0xfa, 0x76, 0x3f, 0xe3, 0x9c, 0x34, 0x3f, 0xf9, 0xdc, 0xbb, 0xc7, 0xc7, 0x0b, 0x4f, 0x1d,
    0x8a, 0x51, 0xe0, 0x4b, 0xcd, 0xb4, 0x59, 0x31, 0xc8, 0x9f, 0x7e, 0xc9, 0xd9, 0x78, 0x73, 0x64,
    0xea, 0xc5, 0xac, 0x83, 0x34, 0xd3, 0xeb, 0xc3, 0xc5, 0x81, 0xa0, 0xff, 0xfa, 0x13, 0x63, 0xeb,
    0x17, 0x0d, 0xdd, 0x51, 0xb7, 0xf0, 0xda, 0x49, 0xd3, 0x16, 0x55, 0x26, 0x29, 0xd4, 0x68, 0x9e,
    0x2b, 0x16, 0xbe, 0x58, 0x7d, 0x47, 0xa1, 0xfc, 0x8f, 0xf8, 0xb8, 0xd1, 0x7a, 0xd0, 0x31, 0xce,
    0x45, 0xcb, 0x3a, 0x8f, 0x95, 0x16, 0x04, 0x28, 0xaf, 0xd7, 0xfb, 0xca, 0xbb, 0x4b, 0x40, 0x7e,
];

const SEEDED_SECRET: [u8; 192] = {
    let mut secret = SECRET;
    let mut i = 0;
    while i < secret.len() {
        let mut word = [0; 8];
        let mut j = 0;
        while j < 8 {
            word[j] = secret[i + j];
            j += 1;
        }
        let n = u64::from_le_bytes(word);
        let keyed = if i % 16 == 0 {
            n.wrapping_add(SEED)
        } else {
            n.wrapping_sub(SEED)
        };
        word = keyed.to_le_bytes();
        j = 0;
        while j < 8 {
            secret[i + j] = word[j];
            j += 1;
        }
        i += 8;
    }
    secret
};

fn le64(bytes: &[u8], i: usize) -> u64 {
    let mut word = [0; 8];
    word.copy_from_slice(&bytes[i..i + 8]);
    u64::from_le_bytes(word)
}

fn le32(bytes: &[u8], i: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[i..i + 4]);
    u32::from_le_bytes(word)
}

fn xor_shift(value: u64, shift: u32) -> u64 {
    value ^ (value >> shift)
}

fn avalanche64(value: u64) -> u64 {
    let value = xor_shift(value, 33).wrapping_mul(PRIME2);
    let value = xor_shift(value, 29).wrapping_mul(PRIME3);
    xor_shift(value, 32)
}

fn avalanche3(value: u64) -> u64 {
    xor_shift(xor_shift(value, 37).wrapping_mul(0x1656_6791_9e37_79f9), 32)
}

fn fold_mul(left: u64, right: u64) -> u64 {
    let product = u128::from(left) * u128::from(right);
    product as u64 ^ (product >> 64) as u64
}

fn mix16(input: &[u8], i: usize, key: usize) -> u64 {
    fold_mul(
        le64(input, i) ^ le64(&SECRET, key).wrapping_add(SEED),
        le64(input, i + 8) ^ le64(&SECRET, key + 8).wrapping_sub(SEED),
    )
}

fn hash_short(input: &[u8]) -> u64 {
    let len = input.len();
    match len {
        0 => avalanche64(SEED ^ le64(&SECRET, 56) ^ le64(&SECRET, 64)),
        1..=3 => {
            let combined = (u64::from(input[0]) << 16)
                | (u64::from(input[len / 2]) << 24)
                | u64::from(input[len - 1])
                | ((len as u64) << 8);
            let key = u64::from(le32(&SECRET, 0) ^ le32(&SECRET, 4)).wrapping_add(SEED);
            avalanche64(combined ^ key)
        }
        4..=8 => {
            let seed = SEED ^ (u64::from((SEED as u32).swap_bytes()) << 32);
            let key = (le64(&SECRET, 8) ^ le64(&SECRET, 16)).wrapping_sub(seed);
            let word = (u64::from(le32(input, 0)) << 32) | u64::from(le32(input, len - 4));
            let word = word ^ key;
            let prime = 0x9fb2_1c65_1e98_df25;
            let word = (word ^ word.rotate_left(49) ^ word.rotate_left(24)).wrapping_mul(prime);
            xor_shift(
                (word ^ ((word >> 35).wrapping_add(len as u64))).wrapping_mul(prime),
                28,
            )
        }
        9..=16 => {
            let lo = le64(input, 0) ^ (le64(&SECRET, 24) ^ le64(&SECRET, 32)).wrapping_add(SEED);
            let hi =
                le64(input, len - 8) ^ (le64(&SECRET, 40) ^ le64(&SECRET, 48)).wrapping_sub(SEED);
            avalanche3(
                (len as u64)
                    .wrapping_add(lo.swap_bytes())
                    .wrapping_add(hi)
                    .wrapping_add(fold_mul(lo, hi)),
            )
        }
        17..=128 => {
            let mut acc = (len as u64).wrapping_mul(PRIME1);
            for i in 0..=(len - 1) / 32 {
                acc = acc
                    .wrapping_add(mix16(input, 16 * i, 32 * i))
                    .wrapping_add(mix16(input, len - 16 * (i + 1), 32 * i + 16));
            }
            avalanche3(acc)
        }
        _ => {
            let mut acc = (len as u64).wrapping_mul(PRIME1);
            for i in 0..8 {
                acc = acc.wrapping_add(mix16(input, 16 * i, 16 * i));
            }
            acc = avalanche3(acc);
            for i in 8..len / 16 {
                acc = acc.wrapping_add(mix16(input, 16 * i, 16 * (i - 8) + 3));
            }
            avalanche3(acc.wrapping_add(mix16(input, len - 16, 119)))
        }
    }
}

const STRIPE: usize = 64;
const STRIPES_PER_BLOCK: usize = (SEEDED_SECRET.len() - STRIPE) / 8;

#[derive(Clone)]
struct Xxh3 {
    acc: [u64; 8],
    buffer: [u8; 4 * STRIPE],
    used: usize,
    stripes: usize,
    length: u64,
}

impl Xxh3 {
    fn new() -> Self {
        Self {
            acc: [
                PRIME32_3, PRIME1, PRIME2, PRIME3, PRIME4, PRIME32_2, PRIME5, PRIME32_1,
            ],
            buffer: [0; 4 * STRIPE],
            used: 0,
            stripes: 0,
            length: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.length += input.len() as u64;
        while !input.is_empty() {
            if self.used == self.buffer.len() {
                // Leave one stripe so the final overlapping stripe is always
                // available, even if the next update writes only one byte.
                for offset in [0, STRIPE, 2 * STRIPE] {
                    accumulate(&mut self.acc, &self.buffer[offset..], &mut self.stripes);
                }
                self.buffer.copy_within(3 * STRIPE.., 0);
                self.used = STRIPE;
            }
            let len = input.len().min(self.buffer.len() - self.used);
            self.buffer[self.used..self.used + len].copy_from_slice(&input[..len]);
            self.used += len;
            input = &input[len..];
        }
    }

    fn digest(&self) -> u64 {
        if self.length <= 240 {
            return hash_short(&self.buffer[..self.used]);
        }
        let mut acc = self.acc;
        let mut stripes = self.stripes;
        for offset in (0..self.used - STRIPE).step_by(STRIPE) {
            accumulate(&mut acc, &self.buffer[offset..], &mut stripes);
        }
        accumulate_stripe(&mut acc, &self.buffer[self.used - STRIPE..], 121);
        let mut result = self.length.wrapping_mul(PRIME1);
        for i in 0..4 {
            result = result.wrapping_add(fold_mul(
                acc[2 * i] ^ le64(&SEEDED_SECRET, 11 + 16 * i),
                acc[2 * i + 1] ^ le64(&SEEDED_SECRET, 19 + 16 * i),
            ));
        }
        avalanche3(result)
    }
}

fn accumulate_stripe(acc: &mut [u64; 8], input: &[u8], key: usize) {
    for lane in 0..8 {
        let data = le64(input, lane * 8);
        let keyed = data ^ le64(&SEEDED_SECRET, key + lane * 8);
        acc[lane ^ 1] = acc[lane ^ 1].wrapping_add(data);
        acc[lane] = acc[lane].wrapping_add((keyed & 0xffff_ffff) * (keyed >> 32));
    }
}

fn accumulate(acc: &mut [u64; 8], input: &[u8], stripes: &mut usize) {
    accumulate_stripe(acc, input, *stripes * 8);
    *stripes += 1;
    if *stripes == STRIPES_PER_BLOCK {
        for (lane, value) in acc.iter_mut().enumerate() {
            *value = (xor_shift(*value, 47) ^ le64(&SEEDED_SECRET, 128 + lane * 8))
                .wrapping_mul(PRIME32_1);
        }
        *stripes = 0;
    }
}

// Field order and spelling come from pg_query 6.1.1's
// pg_query_fingerprint_{conds,defs}.c. In particular, a typed child writes
// its fields directly, and a generic Node child writes its tag first.
fn fingerprint_fields<'a>(
    node: NodeRef<'a>,
    scope: FingerprintScope,
    with_tag: bool,
    empty_strings: &EmptyStrings,
    work: &mut Vec<FingerprintJob<'a>>,
) {
    use FingerprintInput::{Fields, List, Node};
    use FingerprintJob::{BeginField, Bool, Float, Number, Relation, Text, Unsigned, Visit};

    let start = work.len();
    let parent_select = matches!(node, NodeRef::SelectStmt(_));
    let child_scope = |field| FingerprintScope {
        field,
        depth: scope.depth + 1,
        parent_select,
        empty_fields: ["", ""],
    };
    macro_rules! text {
        ($name:expr, $value:expr) => {
            work.push(Text($name, $value))
        };
    }
    macro_rules! field {
        (text $n:ident.$f:ident, $name:expr) => {
            if !$n.$f.is_empty() || scope.empty_fields.contains(&$name) { text!($name, &$n.$f); }
        };
        (present $n:ident.$f:ident, $name:expr) => {
            text!($name, &$n.$f);
        };
        (subscription $n:ident.$f:ident, $name:expr) => {
            if !$n.$f.is_empty() || $n.kind() == protobuf::AlterSubscriptionType::AlterSubscriptionConnection {
                text!($name, &$n.$f);
            }
        };
        (yes $n:ident.$f:ident, $name:expr) => {
            if $n.$f { work.push(Bool($name, true)); }
        };
        (number $n:ident.$f:ident, $name:expr) => {
            if $n.$f != 0 { work.push(Number($name, i64::from($n.$f))); }
        };
        (int32 $n:ident.$f:ident, $name:expr) => {
            if $n.$f != 0 { work.push(Number($name, i64::from($n.$f as i32))); }
        };
        (unsigned $n:ident.$f:ident, $name:expr) => {
            if $n.$f != 0 { work.push(Unsigned($name, $n.$f)); }
        };
        (float $n:ident.$f:ident, $name:expr) => {
            if $n.$f != 0.0 { work.push(Float($name, $n.$f)); }
        };
        (en $n:ident.$f:ident, $name:expr, $ty:ident) => {
            if let Ok(value) = protobuf::$ty::try_from($n.$f) {
                text!($name, value.as_str_name());
            }
        };
        (aexpr $n:ident.$f:ident, $name:expr) => {
            use protobuf::AExprKind::*;
            let kind = $n.kind();
            let kind = match kind { AexprOpAny | AexprIn => AexprOp, _ => kind };
            text!($name, kind.as_str_name());
        };
        (relation $n:ident.$f:ident, $name:expr) => {
            if !$n.$f.is_empty() && $n.relpersistence != "t" {
                work.push(Relation(&$n.$f));
            }
        };
        (target $n:ident.$f:ident, $name:expr) => {
            if !(scope.parent_select && scope.field == "targetList") && !$n.$f.is_empty() {
                text!($name, &$n.$f);
            }
        };
        (string_node $n:ident.$f:ident, $name:expr) => {
            if let Some(value) = $n.$f.as_ref().filter(|value| !value.sval.is_empty()) {
                text!($name, &value.sval);
            }
        };
        (node $n:ident.$f:ident, $name:expr) => {
            if let Some(value) = $n.$f.as_deref() {
                if let Some(child) = node_ref(value) {
                    work.push(BeginField(
                        Node(child),
                        child_scope($name).for_node(value, empty_strings),
                        false,
                    ));
                }
            }
        };
        (fields $n:ident.$f:ident, $name:expr) => {
            if let Some(child) = &$n.$f {
                work.push(BeginField(Fields(child.to_ref()), child_scope($name), false));
            }
        };
        (inline $n:ident.$f:ident, $name:expr) => {
            text!($name, "");
            if let Some(child) = &$n.$f {
                work.push(Visit(Fields(child.to_ref()), FingerprintScope {
                    depth: scope.depth, ..child_scope($name)
                }));
            }
        };
        (list $n:ident.$f:ident, $name:expr) => {
            if !$n.$f.is_empty() {
                let singleton_nil = matches!(&$n.$f[..], [item] if item.node.is_none());
                work.push(BeginField(List(&$n.$f), child_scope($name), singleton_nil));
            }
        };
    }
    macro_rules! label {
        ($bare:ident) => {
            stringify!($bare)
        };
        ($bare:ident, $literal:literal) => {
            $literal
        };
    }
    macro_rules! rules {
        ($($variant:ident $(as $tag:literal)? {
            $($kind:ident $member:ident $(as $name:literal)? $(=> $ty:ident)?,)*
        })*) => {
            match node {
                $(
                    NodeRef::$variant(_message) => {
                        if with_tag { text!("", label!($variant $(, $tag)?)); }
                        $(field!($kind _message.$member, label!($member $(, $name)?) $(, $ty)?);)*
                    }
                )*
                NodeRef::Integer(n) if n.ival != 0 => {
                    work.push(Number("Integerival", i64::from(n.ival)));
                }
                NodeRef::Float(n) => text!("Floatstr", &n.fval),
                NodeRef::Boolean(n) => work.push(Bool("Booleanboolval", n.boolval)),
                NodeRef::String(n) => text!("Stringstr", &n.sval),
                NodeRef::BitString(n) => text!("BitStringstr", &n.bsval),
                _ => {}
            }
        }
    }
    rules! {
        RangeVar {
            fields alias,
            text catalogname,
            yes inh,
            relation relname,
            text relpersistence,
            text schemaname,
        }
        TableFunc {
            list colcollations,
            list coldefexprs,
            list colexprs,
            list colnames,
            list coltypes,
            list coltypmods,
            list colvalexprs,
            node docexpr,
            en functype => TableFuncType,
            list ns_names,
            list ns_uris,
            number ordinalitycol,
            list passingvalexprs,
            node plan,
            node rowexpr,
        }
        IntoClause {
            text access_method as "accessMethod",
            list col_names as "colNames",
            en on_commit as "onCommit" => OnCommitAction,
            list options,
            fields rel,
            yes skip_data as "skipData",
            text table_space_name as "tableSpaceName",
            node view_query as "viewQuery",
        }
        Var {
            number varattno,
            int32 varcollid,
            int32 varlevelsup,
            number varno,
            int32 vartype,
            number vartypmod,
        }
        Param {
            int32 paramcollid,
            number paramid,
            en paramkind => ParamKind,
            int32 paramtype,
            number paramtypmod,
        }
        Aggref {
            list aggargtypes,
            int32 aggcollid,
            list aggdirectargs,
            list aggdistinct,
            node aggfilter,
            int32 aggfnoid,
            text aggkind,
            int32 agglevelsup,
            number aggno,
            list aggorder,
            en aggsplit => AggSplit,
            yes aggstar,
            number aggtransno,
            int32 aggtype,
            yes aggvariadic,
            list args,
            int32 inputcollid,
        }
        GroupingFunc {
            int32 agglevelsup,
            list args,
            list refs,
        }
        WindowFunc {
            node aggfilter,
            list args,
            int32 inputcollid,
            list run_condition as "runCondition",
            yes winagg,
            int32 wincollid,
            int32 winfnoid,
            int32 winref,
            yes winstar,
            int32 wintype,
        }
        WindowFuncRunCondition {
            node arg,
            int32 inputcollid,
            int32 opno,
            yes wfunc_left,
        }
        MergeSupportFunc {
            int32 msfcollid,
            int32 msftype,
        }
        SubscriptingRef {
            node refassgnexpr,
            int32 refcollid,
            int32 refcontainertype,
            int32 refelemtype,
            node refexpr,
            list reflowerindexpr,
            int32 refrestype,
            number reftypmod,
            list refupperindexpr,
        }
        FuncExpr {
            list args,
            int32 funccollid,
            en funcformat => CoercionForm,
            int32 funcid,
            int32 funcresulttype,
            yes funcretset,
            yes funcvariadic,
            int32 inputcollid,
        }
        NamedArgExpr {
            node arg,
            number argnumber,
            text name,
        }
        OpExpr {
            list args,
            int32 inputcollid,
            int32 opcollid,
            int32 opno,
            int32 opresulttype,
            yes opretset,
        }
        ScalarArrayOpExpr {
            list args,
            int32 inputcollid,
            int32 opno,
            yes use_or as "useOr",
        }
        BoolExpr {
            list args,
            en boolop => BoolExprType,
        }
        SubLink {
            list oper_name as "operName",
            number sub_link_id as "subLinkId",
            en sub_link_type as "subLinkType" => SubLinkType,
            node subselect,
            node testexpr,
        }
        SubPlan {
            list args,
            int32 first_col_collation as "firstColCollation",
            int32 first_col_type as "firstColType",
            number first_col_typmod as "firstColTypmod",
            list par_param as "parParam",
            yes parallel_safe,
            list param_ids as "paramIds",
            float per_call_cost,
            number plan_id,
            text plan_name,
            list set_param as "setParam",
            float startup_cost,
            en sub_link_type as "subLinkType" => SubLinkType,
            node testexpr,
            yes unknown_eq_false as "unknownEqFalse",
            yes use_hash_table as "useHashTable",
        }
        AlternativeSubPlan {
            list subplans,
        }
        FieldSelect {
            node arg,
            number fieldnum,
            int32 resultcollid,
            int32 resulttype,
            number resulttypmod,
        }
        FieldStore {
            node arg,
            list fieldnums,
            list newvals,
            int32 resulttype,
        }
        RelabelType {
            node arg,
            en relabelformat => CoercionForm,
            int32 resultcollid,
            int32 resulttype,
            number resulttypmod,
        }
        CoerceViaIo as "CoerceViaIO" {
            node arg,
            en coerceformat => CoercionForm,
            int32 resultcollid,
            int32 resulttype,
        }
        ArrayCoerceExpr {
            node arg,
            en coerceformat => CoercionForm,
            node elemexpr,
            int32 resultcollid,
            int32 resulttype,
            number resulttypmod,
        }
        ConvertRowtypeExpr {
            node arg,
            en convertformat => CoercionForm,
            int32 resulttype,
        }
        CollateExpr {
            node arg,
            int32 coll_oid as "collOid",
        }
        CaseExpr {
            node arg,
            list args,
            int32 casecollid,
            int32 casetype,
            node defresult,
        }
        CaseWhen {
            node expr,
            node result,
        }
        CaseTestExpr {
            int32 collation,
            int32 type_id as "typeId",
            number type_mod as "typeMod",
        }
        ArrayExpr {
            int32 array_collid,
            int32 array_typeid,
            int32 element_typeid,
            list elements,
            yes multidims,
        }
        RowExpr {
            list args,
            list colnames,
            en row_format => CoercionForm,
            int32 row_typeid,
        }
        RowCompareExpr {
            list inputcollids,
            list largs,
            list opfamilies,
            list opnos,
            list rargs,
            en rctype => RowCompareType,
        }
        CoalesceExpr {
            list args,
            int32 coalescecollid,
            int32 coalescetype,
        }
        MinMaxExpr {
            list args,
            int32 inputcollid,
            int32 minmaxcollid,
            int32 minmaxtype,
            en op => MinMaxOp,
        }
        SqlvalueFunction as "SQLValueFunction" {
            en op => SqlValueFunctionOp,
            int32 r#type as "type",
            number typmod,
        }
        XmlExpr {
            list arg_names,
            list args,
            yes indent,
            text name,
            list named_args,
            en op => XmlExprOp,
            int32 r#type as "type",
            number typmod,
            en xmloption => XmlOptionType,
        }
        JsonFormat {
            en encoding => JsonEncoding,
            en format_type => JsonFormatType,
        }
        JsonReturning {
            fields format,
            int32 typid,
            number typmod,
        }
        JsonValueExpr {
            fields format,
            node formatted_expr,
            node raw_expr,
        }
        JsonConstructorExpr {
            yes absent_on_null,
            list args,
            node coercion,
            node func,
            fields returning,
            en r#type as "type" => JsonConstructorType,
            yes unique,
        }
        JsonIsPredicate {
            node expr,
            fields format,
            en item_type => JsonValueType,
            yes unique_keys,
        }
        JsonBehavior {
            en btype => JsonBehaviorType,
            yes coerce,
            node expr,
        }
        JsonExpr {
            int32 collation,
            text column_name,
            fields format,
            node formatted_expr,
            yes omit_quotes,
            fields on_empty,
            fields on_error,
            en op => JsonExprOp,
            list passing_names,
            list passing_values,
            node path_spec,
            fields returning,
            yes use_io_coercion,
            yes use_json_coercion,
            en wrapper => JsonWrapper,
        }
        JsonTablePath {
            text name,
        }
        JsonTablePathScan {
            node child,
            number col_max as "colMax",
            number col_min as "colMin",
            yes error_on_error as "errorOnError",
            fields path,
            node plan,
        }
        JsonTableSiblingJoin {
            node lplan,
            node plan,
            node rplan,
        }
        NullTest {
            node arg,
            yes argisrow,
            en nulltesttype => NullTestType,
        }
        BooleanTest {
            node arg,
            en booltesttype => BoolTestType,
        }
        MergeAction {
            en command_type as "commandType" => CmdType,
            en match_kind as "matchKind" => MergeMatchKind,
            en r#override as "override" => OverridingKind,
            node qual,
            list target_list as "targetList",
            list update_colnos as "updateColnos",
        }
        CoerceToDomain {
            node arg,
            en coercionformat => CoercionForm,
            int32 resultcollid,
            int32 resulttype,
            number resulttypmod,
        }
        CoerceToDomainValue {
            int32 collation,
            int32 type_id as "typeId",
            number type_mod as "typeMod",
        }
        CurrentOfExpr {
            text cursor_name,
            number cursor_param,
            int32 cvarno,
        }
        NextValueExpr {
            int32 seqid,
            int32 type_id as "typeId",
        }
        InferenceElem {
            node expr,
            int32 infercollid,
            int32 inferopclass,
        }
        TargetEntry {
            node expr,
            yes resjunk,
            text resname,
            number resno,
            number resorigcol,
            int32 resorigtbl,
            int32 ressortgroupref,
        }
        RangeTblRef {
            number rtindex,
        }
        JoinExpr {
            fields alias,
            yes is_natural as "isNatural",
            fields join_using_alias,
            en jointype => JoinType,
            node larg,
            node quals,
            node rarg,
            number rtindex,
            list using_clause as "usingClause",
        }
        FromExpr {
            list fromlist,
            node quals,
        }
        OnConflictExpr {
            en action => OnConflictAction,
            list arbiter_elems as "arbiterElems",
            node arbiter_where as "arbiterWhere",
            int32 constraint,
            number excl_rel_index as "exclRelIndex",
            list excl_rel_tlist as "exclRelTlist",
            list on_conflict_set as "onConflictSet",
            node on_conflict_where as "onConflictWhere",
        }
        Query {
            yes can_set_tag as "canSetTag",
            en command_type as "commandType" => CmdType,
            list constraint_deps as "constraintDeps",
            list cte_list as "cteList",
            list distinct_clause as "distinctClause",
            list group_clause as "groupClause",
            yes group_distinct as "groupDistinct",
            list grouping_sets as "groupingSets",
            yes has_aggs as "hasAggs",
            yes has_distinct_on as "hasDistinctOn",
            yes has_for_update as "hasForUpdate",
            yes has_modifying_cte as "hasModifyingCTE",
            yes has_recursive as "hasRecursive",
            yes has_row_security as "hasRowSecurity",
            yes has_sub_links as "hasSubLinks",
            yes has_target_srfs as "hasTargetSRFs",
            yes has_window_funcs as "hasWindowFuncs",
            node having_qual as "havingQual",
            yes is_return as "isReturn",
            fields jointree,
            node limit_count as "limitCount",
            node limit_offset as "limitOffset",
            en limit_option as "limitOption" => LimitOption,
            list merge_action_list as "mergeActionList",
            node merge_join_condition as "mergeJoinCondition",
            number merge_target_relation as "mergeTargetRelation",
            fields on_conflict as "onConflict",
            en r#override as "override" => OverridingKind,
            en query_source as "querySource" => QuerySource,
            number result_relation as "resultRelation",
            list returning_list as "returningList",
            list row_marks as "rowMarks",
            list rtable,
            list rteperminfos,
            node set_operations as "setOperations",
            list sort_clause as "sortClause",
            number stmt_len,
            number stmt_location,
            list target_list as "targetList",
            node utility_stmt as "utilityStmt",
            list window_clause as "windowClause",
            list with_check_options as "withCheckOptions",
        }
        TypeName {
            list array_bounds as "arrayBounds",
            list names,
            yes pct_type,
            yes setof,
            int32 type_oid as "typeOid",
            number typemod,
            list typmods,
        }
        ColumnRef {
            list fields,
        }
        AExpr as "A_Expr" {
            aexpr kind,
            node lexpr,
            list name,
            node rexpr,
        }
        TypeCast {
            node arg,
            fields type_name as "typeName",
        }
        CollateClause {
            node arg,
            list collname,
        }
        RoleSpec {
            text rolename,
            en roletype => RoleSpecType,
        }
        FuncCall {
            yes agg_distinct,
            node agg_filter,
            list agg_order,
            yes agg_star,
            yes agg_within_group,
            list args,
            yes func_variadic,
            en funcformat => CoercionForm,
            list funcname,
            fields over,
        }
        AStar as "A_Star" {}
        AIndices as "A_Indices" {
            yes is_slice,
            node lidx,
            node uidx,
        }
        AIndirection as "A_Indirection" {
            node arg,
            list indirection,
        }
        AArrayExpr as "A_ArrayExpr" {
            list elements,
        }
        ResTarget {
            list indirection,
            target name,
            node val,
        }
        MultiAssignRef {
            number colno,
            number ncolumns,
            node source,
        }
        SortBy {
            node node,
            en sortby_dir => SortByDir,
            en sortby_nulls => SortByNulls,
            list use_op as "useOp",
        }
        WindowDef {
            node end_offset as "endOffset",
            number frame_options as "frameOptions",
            text name,
            list order_clause as "orderClause",
            list partition_clause as "partitionClause",
            text refname,
            node start_offset as "startOffset",
        }
        RangeSubselect {
            fields alias,
            yes lateral,
            node subquery,
        }
        RangeFunction {
            fields alias,
            list coldeflist,
            list functions,
            yes is_rowsfrom,
            yes lateral,
            yes ordinality,
        }
        RangeTableFunc {
            fields alias,
            list columns,
            node docexpr,
            yes lateral,
            list namespaces,
            node rowexpr,
        }
        RangeTableFuncCol {
            node coldefexpr,
            node colexpr,
            text colname,
            yes for_ordinality,
            yes is_not_null,
            fields type_name as "typeName",
        }
        RangeTableSample {
            list args,
            list method,
            node relation,
            node repeatable,
        }
        ColumnDef {
            fields coll_clause as "collClause",
            int32 coll_oid as "collOid",
            text colname,
            text compression,
            list constraints,
            node cooked_default,
            list fdwoptions,
            text generated,
            text identity,
            fields identity_sequence as "identitySequence",
            number inhcount,
            yes is_from_type,
            yes is_local,
            yes is_not_null,
            node raw_default,
            text storage,
            text storage_name,
            fields type_name as "typeName",
        }
        TableLikeClause {
            int32 options,
            fields relation,
            int32 relation_oid as "relationOid",
        }
        IndexElem {
            list collation,
            node expr,
            text indexcolname,
            text name,
            en nulls_ordering => SortByNulls,
            list opclass,
            list opclassopts,
            en ordering => SortByDir,
        }
        DefElem {
            node arg,
            en defaction => DefElemAction,
            text defname,
            text defnamespace,
        }
        LockingClause {
            list locked_rels as "lockedRels",
            en strength => LockClauseStrength,
            en wait_policy as "waitPolicy" => LockWaitPolicy,
        }
        XmlSerialize {
            node expr,
            yes indent,
            fields type_name as "typeName",
            en xmloption => XmlOptionType,
        }
        PartitionElem {
            list collation,
            node expr,
            text name,
            list opclass,
        }
        PartitionSpec {
            list part_params as "partParams",
            en strategy => PartitionStrategy,
        }
        PartitionBoundSpec {
            yes is_default,
            list listdatums,
            list lowerdatums,
            number modulus,
            number remainder,
            text strategy,
            list upperdatums,
        }
        PartitionRangeDatum {
            en kind => PartitionRangeDatumKind,
            node value,
        }
        SinglePartitionSpec {}
        PartitionCmd {
            fields bound,
            yes concurrent,
            fields name,
        }
        RangeTblEntry {
            fields alias,
            list colcollations,
            list coltypes,
            list coltypmods,
            int32 ctelevelsup,
            text ctename,
            text enrname,
            float enrtuples,
            fields eref,
            yes funcordinality,
            list functions,
            yes in_from_cl as "inFromCl",
            yes inh,
            fields join_using_alias,
            list joinaliasvars,
            list joinleftcols,
            number joinmergedcols,
            list joinrightcols,
            en jointype => JoinType,
            yes lateral,
            int32 perminfoindex,
            int32 relid,
            text relkind,
            number rellockmode,
            en rtekind => RteKind,
            list security_quals as "securityQuals",
            yes security_barrier,
            yes self_reference,
            fields subquery,
            fields tablefunc,
            fields tablesample,
            list values_lists,
        }
        RtepermissionInfo as "RTEPermissionInfo" {
            int32 check_as_user as "checkAsUser",
            yes inh,
            int32 relid,
            unsigned required_perms as "requiredPerms",
        }
        RangeTblFunction {
            list funccolcollations,
            number funccolcount,
            list funccolnames,
            list funccoltypes,
            list funccoltypmods,
            node funcexpr,
        }
        TableSampleClause {
            list args,
            node repeatable,
            int32 tsmhandler,
        }
        WithCheckOption {
            yes cascaded,
            en kind => WcoKind,
            text polname,
            node qual,
            text relname,
        }
        SortGroupClause {
            int32 eqop,
            yes hashable,
            yes nulls_first,
            int32 sortop,
            int32 tle_sort_group_ref as "tleSortGroupRef",
        }
        GroupingSet {
            list content,
            en kind => GroupingSetKind,
        }
        WindowClause {
            yes copied_order as "copiedOrder",
            int32 end_in_range_func as "endInRangeFunc",
            node end_offset as "endOffset",
            number frame_options as "frameOptions",
            yes in_range_asc as "inRangeAsc",
            int32 in_range_coll as "inRangeColl",
            yes in_range_nulls_first as "inRangeNullsFirst",
            text name,
            list order_clause as "orderClause",
            list partition_clause as "partitionClause",
            text refname,
            int32 start_in_range_func as "startInRangeFunc",
            node start_offset as "startOffset",
            int32 winref,
        }
        RowMarkClause {
            yes pushed_down as "pushedDown",
            int32 rti,
            en strength => LockClauseStrength,
            en wait_policy as "waitPolicy" => LockWaitPolicy,
        }
        WithClause {
            list ctes,
            yes recursive,
        }
        InferClause {
            text conname,
            list index_elems as "indexElems",
            node where_clause as "whereClause",
        }
        OnConflictClause {
            en action => OnConflictAction,
            fields infer,
            list target_list as "targetList",
            node where_clause as "whereClause",
        }
        CtesearchClause as "CTESearchClause" {
            yes search_breadth_first,
            list search_col_list,
            text search_seq_column,
        }
        CtecycleClause as "CTECycleClause" {
            list cycle_col_list,
            int32 cycle_mark_collation,
            text cycle_mark_column,
            node cycle_mark_default,
            int32 cycle_mark_neop,
            int32 cycle_mark_type,
            number cycle_mark_typmod,
            node cycle_mark_value,
            text cycle_path_column,
        }
        CommonTableExpr {
            list aliascolnames,
            list ctecolcollations,
            list ctecolnames,
            list ctecoltypes,
            list ctecoltypmods,
            en ctematerialized => CteMaterialize,
            text ctename,
            node ctequery,
            yes cterecursive,
            number cterefcount,
            fields cycle_clause,
            fields search_clause,
        }
        MergeWhenClause {
            en command_type as "commandType" => CmdType,
            node condition,
            en match_kind as "matchKind" => MergeMatchKind,
            en r#override as "override" => OverridingKind,
            list target_list as "targetList",
            list values,
        }
        TriggerTransition {
            yes is_new as "isNew",
            yes is_table as "isTable",
            text name,
        }
        JsonOutput {
            fields returning,
            fields type_name as "typeName",
        }
        JsonArgument {
            text name,
            fields val,
        }
        JsonFuncExpr {
            text column_name,
            fields context_item,
            fields on_empty,
            fields on_error,
            en op => JsonExprOp,
            fields output,
            list passing,
            node pathspec,
            en quotes => JsonQuotes,
            en wrapper => JsonWrapper,
        }
        JsonTablePathSpec {
            text name,
            node string,
        }
        JsonTable {
            fields alias,
            list columns,
            fields context_item,
            yes lateral,
            fields on_error,
            list passing,
            fields pathspec,
        }
        JsonTableColumn {
            en coltype => JsonTableColumnType,
            list columns,
            fields format,
            text name,
            fields on_empty,
            fields on_error,
            fields pathspec,
            en quotes => JsonQuotes,
            fields type_name as "typeName",
            en wrapper => JsonWrapper,
        }
        JsonKeyValue {
            node key,
            fields value,
        }
        JsonParseExpr {
            fields expr,
            fields output,
            yes unique_keys,
        }
        JsonScalarExpr {
            node expr,
            fields output,
        }
        JsonSerializeExpr {
            fields expr,
            fields output,
        }
        JsonObjectConstructor {
            yes absent_on_null,
            list exprs,
            fields output,
            yes unique,
        }
        JsonArrayConstructor {
            yes absent_on_null,
            list exprs,
            fields output,
        }
        JsonArrayQueryConstructor {
            yes absent_on_null,
            fields format,
            fields output,
            node query,
        }
        JsonAggConstructor {
            node agg_filter,
            list agg_order,
            fields output,
            fields over,
        }
        JsonObjectAgg {
            yes absent_on_null,
            fields arg,
            fields constructor,
            yes unique,
        }
        JsonArrayAgg {
            yes absent_on_null,
            fields arg,
            fields constructor,
        }
        RawStmt {
            node stmt,
        }
        InsertStmt {
            list cols,
            fields on_conflict_clause as "onConflictClause",
            en r#override as "override" => OverridingKind,
            fields relation,
            list returning_list as "returningList",
            node select_stmt as "selectStmt",
            fields with_clause as "withClause",
        }
        DeleteStmt {
            fields relation,
            list returning_list as "returningList",
            list using_clause as "usingClause",
            node where_clause as "whereClause",
            fields with_clause as "withClause",
        }
        UpdateStmt {
            list from_clause as "fromClause",
            fields relation,
            list returning_list as "returningList",
            list target_list as "targetList",
            node where_clause as "whereClause",
            fields with_clause as "withClause",
        }
        MergeStmt {
            node join_condition as "joinCondition",
            list merge_when_clauses as "mergeWhenClauses",
            fields relation,
            list returning_list as "returningList",
            node source_relation as "sourceRelation",
            fields with_clause as "withClause",
        }
        SelectStmt {
            yes all,
            list distinct_clause as "distinctClause",
            list from_clause as "fromClause",
            list group_clause as "groupClause",
            yes group_distinct as "groupDistinct",
            node having_clause as "havingClause",
            fields into_clause as "intoClause",
            fields larg,
            node limit_count as "limitCount",
            node limit_offset as "limitOffset",
            en limit_option as "limitOption" => LimitOption,
            list locking_clause as "lockingClause",
            en op => SetOperation,
            fields rarg,
            list sort_clause as "sortClause",
            list target_list as "targetList",
            list values_lists as "valuesLists",
            node where_clause as "whereClause",
            list window_clause as "windowClause",
            fields with_clause as "withClause",
        }
        SetOperationStmt {
            yes all,
            list col_collations as "colCollations",
            list col_types as "colTypes",
            list col_typmods as "colTypmods",
            list group_clauses as "groupClauses",
            node larg,
            en op => SetOperation,
            node rarg,
        }
        ReturnStmt {
            node returnval,
        }
        PlassignStmt as "PLAssignStmt" {
            list indirection,
            text name,
            number nnames,
            fields val,
        }
        CreateSchemaStmt {
            fields authrole,
            yes if_not_exists,
            list schema_elts as "schemaElts",
            text schemaname,
        }
        AlterTableStmt {
            list cmds,
            yes missing_ok,
            en objtype => ObjectType,
            fields relation,
        }
        ReplicaIdentityStmt {
            text identity_type,
            text name,
        }
        AlterTableCmd {
            en behavior => DropBehavior,
            node def,
            yes missing_ok,
            text name,
            fields newowner,
            number num,
            yes recurse,
            en subtype => AlterTableType,
        }
        AlterCollationStmt {
            list collname,
        }
        AlterDomainStmt {
            en behavior => DropBehavior,
            node def,
            yes missing_ok,
            text name,
            text subtype,
            list type_name as "typeName",
        }
        GrantStmt {
            en behavior => DropBehavior,
            yes grant_option,
            list grantees,
            fields grantor,
            yes is_grant,
            list objects,
            en objtype => ObjectType,
            list privileges,
            en targtype => GrantTargetType,
        }
        ObjectWithArgs {
            yes args_unspecified,
            list objargs,
            list objfuncargs,
            list objname,
        }
        AccessPriv {
            list cols,
            text priv_name,
        }
        GrantRoleStmt {
            en behavior => DropBehavior,
            list granted_roles,
            list grantee_roles,
            fields grantor,
            yes is_grant,
            list opt,
        }
        AlterDefaultPrivilegesStmt {
            fields action,
            list options,
        }
        CopyStmt {
            list attlist,
            text filename,
            yes is_from,
            yes is_program,
            list options,
            node query,
            fields relation,
            node where_clause as "whereClause",
        }
        VariableSetStmt {
            list args,
            yes is_local,
            en kind => VariableSetKind,
            text name,
        }
        VariableShowStmt {
            text name,
        }
        CreateStmt {
            text access_method as "accessMethod",
            list constraints,
            yes if_not_exists,
            list inh_relations as "inhRelations",
            fields of_typename as "ofTypename",
            en oncommit => OnCommitAction,
            list options,
            fields partbound,
            fields partspec,
            fields relation,
            list table_elts as "tableElts",
            text tablespacename,
        }
        Constraint {
            text access_method,
            text conname,
            en contype => ConstrType,
            text cooked_expr,
            yes deferrable,
            list exclusions,
            list fk_attrs,
            text fk_del_action,
            list fk_del_set_cols,
            text fk_matchtype,
            text fk_upd_action,
            text generated_when,
            list including,
            text indexname,
            text indexspace,
            number inhcount,
            yes initdeferred,
            yes initially_valid,
            yes is_no_inherit,
            list keys,
            yes nulls_not_distinct,
            list old_conpfeqop,
            int32 old_pktable_oid,
            list options,
            list pk_attrs,
            fields pktable,
            node raw_expr,
            yes reset_default_tblspc,
            yes skip_validation,
            node where_clause,
        }
        CreateTableSpaceStmt {
            list options,
            fields owner,
            text tablespacename,
        }
        DropTableSpaceStmt {
            yes missing_ok,
            text tablespacename,
        }
        AlterTableSpaceOptionsStmt {
            yes is_reset as "isReset",
            list options,
            text tablespacename,
        }
        AlterTableMoveAllStmt {
            text new_tablespacename,
            yes nowait,
            en objtype => ObjectType,
            text orig_tablespacename,
            list roles,
        }
        CreateExtensionStmt {
            text extname,
            yes if_not_exists,
            list options,
        }
        AlterExtensionStmt {
            text extname,
            list options,
        }
        AlterExtensionContentsStmt {
            number action,
            text extname,
            node object,
            en objtype => ObjectType,
        }
        CreateFdwStmt {
            text fdwname,
            list func_options,
            list options,
        }
        AlterFdwStmt {
            text fdwname,
            list func_options,
            list options,
        }
        CreateForeignServerStmt {
            text fdwname,
            yes if_not_exists,
            list options,
            text servername,
            text servertype,
            text version,
        }
        AlterForeignServerStmt {
            yes has_version,
            list options,
            text servername,
            text version,
        }
        CreateForeignTableStmt {
            inline base_stmt as "base",
            list options,
            text servername,
        }
        CreateUserMappingStmt {
            yes if_not_exists,
            list options,
            text servername,
            fields user,
        }
        AlterUserMappingStmt {
            list options,
            text servername,
            fields user,
        }
        DropUserMappingStmt {
            yes missing_ok,
            text servername,
            fields user,
        }
        ImportForeignSchemaStmt {
            en list_type => ImportForeignSchemaType,
            text local_schema,
            list options,
            text remote_schema,
            text server_name,
            list table_list,
        }
        CreatePolicyStmt {
            text cmd_name,
            yes permissive,
            text policy_name,
            node qual,
            list roles,
            fields table,
            node with_check,
        }
        AlterPolicyStmt {
            text policy_name,
            node qual,
            list roles,
            fields table,
            node with_check,
        }
        CreateAmStmt {
            text amname,
            text amtype,
            list handler_name,
        }
        CreateTrigStmt {
            list args,
            list columns,
            fields constrrel,
            yes deferrable,
            number events,
            list funcname,
            yes initdeferred,
            yes isconstraint,
            fields relation,
            yes replace,
            yes row,
            number timing,
            list transition_rels as "transitionRels",
            text trigname,
            node when_clause as "whenClause",
        }
        CreateEventTrigStmt {
            text eventname,
            list funcname,
            text trigname,
            list whenclause,
        }
        AlterEventTrigStmt {
            text tgenabled,
            text trigname,
        }
        CreatePlangStmt as "CreatePLangStmt" {
            list plhandler,
            list plinline,
            text plname,
            yes pltrusted,
            list plvalidator,
            yes replace,
        }
        CreateRoleStmt {
            list options,
            text role,
            en stmt_type => RoleStmtType,
        }
        AlterRoleStmt {
            number action,
            list options,
            fields role,
        }
        AlterRoleSetStmt {
            text database,
            fields role,
            fields setstmt,
        }
        DropRoleStmt {
            yes missing_ok,
            list roles,
        }
        CreateSeqStmt {
            yes for_identity,
            yes if_not_exists,
            list options,
            int32 owner_id as "ownerId",
            fields sequence,
        }
        AlterSeqStmt {
            yes for_identity,
            yes missing_ok,
            list options,
            fields sequence,
        }
        DefineStmt {
            list args,
            list definition,
            list defnames,
            yes if_not_exists,
            en kind => ObjectType,
            yes oldstyle,
            yes replace,
        }
        CreateDomainStmt {
            fields coll_clause as "collClause",
            list constraints,
            list domainname,
            fields type_name as "typeName",
        }
        CreateOpClassStmt {
            text amname,
            fields datatype,
            yes is_default as "isDefault",
            list items,
            list opclassname,
            list opfamilyname,
        }
        CreateOpClassItem {
            list class_args,
            number itemtype,
            fields name,
            number number,
            list order_family,
            fields storedtype,
        }
        CreateOpFamilyStmt {
            text amname,
            list opfamilyname,
        }
        AlterOpFamilyStmt {
            text amname,
            yes is_drop as "isDrop",
            list items,
            list opfamilyname,
        }
        DropStmt {
            en behavior => DropBehavior,
            yes concurrent,
            yes missing_ok,
            list objects,
            en remove_type as "removeType" => ObjectType,
        }
        TruncateStmt {
            en behavior => DropBehavior,
            list relations,
            yes restart_seqs,
        }
        CommentStmt {
            text comment,
            node object,
            en objtype => ObjectType,
        }
        SecLabelStmt {
            text label,
            node object,
            en objtype => ObjectType,
            text provider,
        }
        DeclareCursorStmt {
            number options,
            node query,
        }
        ClosePortalStmt {}
        FetchStmt {
            en direction => FetchDirection,
            number how_many as "howMany",
            yes ismove,
        }
        IndexStmt {
            text access_method as "accessMethod",
            yes concurrent,
            yes deferrable,
            list exclude_op_names as "excludeOpNames",
            text idxcomment,
            text idxname,
            yes if_not_exists,
            list index_including_params as "indexIncludingParams",
            int32 index_oid as "indexOid",
            list index_params as "indexParams",
            yes initdeferred,
            yes isconstraint,
            yes nulls_not_distinct,
            int32 old_create_subid as "oldCreateSubid",
            int32 old_first_relfilelocator_subid as "oldFirstRelfilelocatorSubid",
            int32 old_number as "oldNumber",
            list options,
            yes primary,
            fields relation,
            yes reset_default_tblspc,
            text table_space as "tableSpace",
            yes transformed,
            yes unique,
            node where_clause as "whereClause",
        }
        CreateStatsStmt {
            list defnames,
            list exprs,
            yes if_not_exists,
            list relations,
            list stat_types,
            text stxcomment,
            yes transformed,
        }
        StatsElem {
            node expr,
            text name,
        }
        AlterStatsStmt {
            list defnames,
            yes missing_ok,
            node stxstattarget,
        }
        CreateFunctionStmt {
            list funcname,
            yes is_procedure,
            list parameters,
            yes replace,
            fields return_type as "returnType",
            node sql_body,
        }
        FunctionParameter {
            fields arg_type as "argType",
            node defexpr,
            en mode => FunctionParameterMode,
        }
        AlterFunctionStmt {
            list actions,
            fields func,
            en objtype => ObjectType,
        }
        DoStmt {}
        InlineCodeBlock {
            yes atomic,
            yes lang_is_trusted as "langIsTrusted",
            int32 lang_oid as "langOid",
            text source_text,
        }
        CallStmt {
            fields funccall,
            fields funcexpr,
            list outargs,
        }
        CallContext {
            yes atomic,
        }
        RenameStmt {
            en behavior => DropBehavior,
            yes missing_ok,
            text newname,
            node object,
            fields relation,
            en relation_type as "relationType" => ObjectType,
            en rename_type as "renameType" => ObjectType,
            text subname,
        }
        AlterObjectDependsStmt {
            string_node extname,
            node object,
            en object_type as "objectType" => ObjectType,
            fields relation,
            yes remove,
        }
        AlterObjectSchemaStmt {
            yes missing_ok,
            text newschema,
            node object,
            en object_type as "objectType" => ObjectType,
            fields relation,
        }
        AlterOwnerStmt {
            fields newowner,
            node object,
            en object_type as "objectType" => ObjectType,
            fields relation,
        }
        AlterOperatorStmt {
            fields opername,
            list options,
        }
        AlterTypeStmt {
            list options,
            list type_name as "typeName",
        }
        RuleStmt {
            list actions,
            en event => CmdType,
            yes instead,
            fields relation,
            yes replace,
            text rulename,
            node where_clause as "whereClause",
        }
        NotifyStmt {
            text payload,
        }
        ListenStmt {}
        UnlistenStmt {}
        TransactionStmt {
            yes chain,
            en kind => TransactionStmtKind,
        }
        CompositeTypeStmt {
            list coldeflist,
            fields typevar,
        }
        CreateEnumStmt {
            list type_name as "typeName",
            list vals,
        }
        CreateRangeStmt {
            list params,
            list type_name as "typeName",
        }
        AlterEnumStmt {
            present new_val as "newVal",
            yes new_val_is_after as "newValIsAfter",
            text new_val_neighbor as "newValNeighbor",
            text old_val as "oldVal",
            yes skip_if_new_val_exists as "skipIfNewValExists",
            list type_name as "typeName",
        }
        ViewStmt {
            list aliases,
            list options,
            node query,
            yes replace,
            fields view,
            en with_check_option as "withCheckOption" => ViewCheckOption,
        }
        LoadStmt {
            present filename,
        }
        CreatedbStmt {
            text dbname,
            list options,
        }
        AlterDatabaseStmt {
            text dbname,
            list options,
        }
        AlterDatabaseRefreshCollStmt {
            text dbname,
        }
        AlterDatabaseSetStmt {
            text dbname,
            fields setstmt,
        }
        DropdbStmt {
            text dbname,
            yes missing_ok,
            list options,
        }
        AlterSystemStmt {
            fields setstmt,
        }
        ClusterStmt {
            text indexname,
            list params,
            fields relation,
        }
        VacuumStmt {
            yes is_vacuumcmd,
            list options,
            list rels,
        }
        VacuumRelation {
            int32 oid,
            fields relation,
            list va_cols,
        }
        ExplainStmt {
            list options,
            node query,
        }
        CreateTableAsStmt {
            yes if_not_exists,
            fields into,
            yes is_select_into,
            en objtype => ObjectType,
            node query,
        }
        RefreshMatViewStmt {
            yes concurrent,
            fields relation,
            yes skip_data as "skipData",
        }
        CheckPointStmt {}
        DiscardStmt {
            en target => DiscardMode,
        }
        LockStmt {
            number mode,
            yes nowait,
            list relations,
        }
        ConstraintsSetStmt {
            list constraints,
            yes deferred,
        }
        ReindexStmt {
            en kind => ReindexObjectType,
            text name,
            list params,
            fields relation,
        }
        CreateConversionStmt {
            list conversion_name,
            yes def,
            present for_encoding_name,
            list func_name,
            present to_encoding_name,
        }
        CreateCastStmt {
            en context => CoercionContext,
            fields func,
            yes inout,
            fields sourcetype,
            fields targettype,
        }
        CreateTransformStmt {
            fields fromsql,
            text lang,
            yes replace,
            fields tosql,
            fields type_name,
        }
        PrepareStmt {
            list argtypes,
            node query,
        }
        ExecuteStmt {
            list params,
        }
        DeallocateStmt {
            yes isall,
        }
        DropOwnedStmt {
            en behavior => DropBehavior,
            list roles,
        }
        ReassignOwnedStmt {
            fields newrole,
            list roles,
        }
        AlterTsdictionaryStmt as "AlterTSDictionaryStmt" {
            list dictname,
            list options,
        }
        AlterTsconfigurationStmt as "AlterTSConfigurationStmt" {
            list cfgname,
            list dicts,
            en kind => AlterTsConfigType,
            yes missing_ok,
            yes r#override as "override",
            yes replace,
            list tokentype,
        }
        PublicationTable {
            list columns,
            fields relation,
            node where_clause as "whereClause",
        }
        PublicationObjSpec {
            text name,
            en pubobjtype => PublicationObjSpecType,
            fields pubtable,
        }
        CreatePublicationStmt {
            yes for_all_tables,
            list options,
            text pubname,
            list pubobjects,
        }
        AlterPublicationStmt {
            en action => AlterPublicationAction,
            yes for_all_tables,
            list options,
            text pubname,
            list pubobjects,
        }
        CreateSubscriptionStmt {
            present conninfo,
            list options,
            list publication,
            text subname,
        }
        AlterSubscriptionStmt {
            subscription conninfo,
            en kind => AlterSubscriptionType,
            list options,
            list publication,
            text subname,
        }
        DropSubscriptionStmt {
            en behavior => DropBehavior,
            yes missing_ok,
            text subname,
        }
    }
    work[start..].reverse();
}

// PostgreSQL's pg_qsort, from src/include/lib/sort_template.h. Its tie order
// is observable when a multi-column UPDATE visits the same literal twice.
// The fingerprint list walker also takes the first item for equal digests.
// Copyright (c) 2021-2024, PostgreSQL Global Development Group
/*
 * Copyright (c) 1992, 1993
 *   The Regents of the University of California.  All rights reserved.
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions
 * are met:
 * 1. Redistributions of source code must retain the above copyright
 *   notice, this list of conditions and the following disclaimer.
 * 2. Redistributions in binary form must reproduce the above copyright
 *   notice, this list of conditions and the following disclaimer in the
 *   documentation and/or other materials provided with the distribution.
 * 3. Neither the name of the University nor the names of its contributors
 *   may be used to endorse or promote products derived from this software
 *   without specific prior written permission.
 *
 * THIS SOFTWARE IS PROVIDED BY THE REGENTS AND CONTRIBUTORS ``AS IS'' AND
 * ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
 * IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
 * ARE DISCLAIMED.  IN NO EVENT SHALL THE REGENTS OR CONTRIBUTORS BE LIABLE
 * FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
 * DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS
 * OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
 * HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
 * LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
 * OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF
 * SUCH DAMAGE.
 */
fn reference_sort<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
    let median = |items: &[T], a: usize, b: usize, c: usize| {
        let (ka, kb, kc) = (key(&items[a]), key(&items[b]), key(&items[c]));
        if ka < kb {
            if kb < kc {
                b
            } else if ka < kc {
                c
            } else {
                a
            }
        } else if kb > kc {
            b
        } else if ka < kc {
            a
        } else {
            c
        }
    };
    let mut work = vec![(0, items.len())];
    while let Some((start, len)) = work.pop() {
        let part = &mut items[start..start + len];
        if len < 7 {
            for i in 1..len {
                for j in (1..=i).rev() {
                    if key(&part[j - 1]) <= key(&part[j]) {
                        break;
                    }
                    part.swap(j - 1, j);
                }
            }
            continue;
        }
        if part.windows(2).all(|pair| key(&pair[0]) <= key(&pair[1])) {
            continue;
        }

        let mut middle = len / 2;
        if len > 40 {
            let distance = len / 8;
            let left = median(part, 0, distance, 2 * distance);
            let right = median(part, len - 1 - 2 * distance, len - 1 - distance, len - 1);
            middle = median(
                part,
                left,
                median(part, middle - distance, middle, middle + distance),
                right,
            );
        } else if len > 7 {
            middle = median(part, 0, middle, len - 1);
        }
        part.swap(0, middle);
        let pivot = key(&part[0]);

        // Gather equal keys at the edges, then swap them back to the middle.
        let (mut left_equal, mut left) = (1, 1);
        let (mut right_equal, mut right) = (len, len);
        loop {
            while left < right {
                let k = key(&part[left]);
                if k > pivot {
                    break;
                }
                if k == pivot {
                    part.swap(left_equal, left);
                    left_equal += 1;
                }
                left += 1;
            }
            while left < right {
                let k = key(&part[right - 1]);
                if k < pivot {
                    break;
                }
                if k == pivot {
                    right_equal -= 1;
                    part.swap(right - 1, right_equal);
                }
                right -= 1;
            }
            if left == right {
                break;
            }
            part.swap(left, right - 1);
            left += 1;
            right -= 1;
        }
        let left_len = left - left_equal;
        let right_len = right_equal - right;
        let move_left = left_equal.min(left_len);
        let move_right = (len - right_equal).min(right_len);
        for i in 0..move_left {
            part.swap(i, left - move_left + i);
        }
        for i in 0..move_right {
            part.swap(left + i, len - move_right + i);
        }
        if left_len > 1 {
            work.push((start, left_len));
        }
        if right_len > 1 {
            work.push((start + len - right_len, right_len));
        }
    }
}

// Protobuf uses the empty string for an absent scalar. Recover presence
// from the statement's tokens when a fingerprint can distinguish the two.
fn record_statement_empty_strings(
    sql: &str,
    raw: &protobuf::RawStmt,
    empty_strings: &mut EmptyStrings,
) {
    let Some(stmt) = raw.stmt.as_deref() else {
        return;
    };
    let Some(root) = node_ref(stmt).filter(|&node| needs_empty_string_source(node)) else {
        return;
    };
    let start = raw.stmt_location as usize;
    let end = if raw.stmt_len > 0 {
        start.saturating_add(raw.stmt_len as usize)
    } else {
        sql.len()
    };
    let Some(source) = sql.get(start..end) else {
        return;
    };
    let (source, mut atomic_bodies) = if matches!(root, NodeRef::CreateFunctionStmt(_)) {
        let Ok(tokens) = tokenize(source) else {
            return;
        };
        let Some(first) = tokens.first() else {
            return;
        };
        let bodies = atomic_statement_sources(source, &tokens);
        let Some(source) = source.get(first.span.start..) else {
            return;
        };
        (source, bodies)
    } else {
        (source, HashMap::new())
    };

    let mut work: Vec<(&Node, &str)> = vec![(stmt, source)];
    while let Some((stmt, source)) = work.pop() {
        let Some(node) = node_ref(stmt).filter(|&node| needs_empty_string_source(node)) else {
            continue;
        };
        if let NodeRef::CreateFunctionStmt(routine) = node {
            if let (Some(stmts), Some(sources)) = (
                atomic_statements(routine),
                atomic_bodies.remove(&source.as_ptr()),
            ) {
                work.extend(stmts.iter().zip(sources));
            }
        } else if let Ok(tokens) = tokenize(source) {
            if let NodeRef::RuleStmt(rule) = node {
                push_rule_actions(&rule.actions, source, &tokens, &mut work);
            } else {
                record_empty_strings(stmt, &tokens, empty_strings);
            }
        }
    }
}

fn needs_empty_string_source(node: NodeRef<'_>) -> bool {
    use NodeRef::*;
    match node {
        CommentStmt(stmt) => stmt.comment.is_empty(),
        SecLabelStmt(stmt) => stmt.provider.is_empty() || stmt.label.is_empty(),
        NotifyStmt(stmt) => stmt.payload.is_empty(),
        CopyStmt(stmt) => stmt.filename.is_empty(),
        CreateForeignServerStmt(stmt) => stmt.servertype.is_empty() || stmt.version.is_empty(),
        AlterForeignServerStmt(stmt) => stmt.version.is_empty(),
        AlterEnumStmt(stmt) => stmt.old_val.is_empty() || stmt.new_val_neighbor.is_empty(),
        CreateFunctionStmt(stmt) => atomic_statements(stmt).is_some(),
        // NOTIFY is the only utility statement allowed in a rule action.
        RuleStmt(stmt) => stmt.actions.iter().any(|action| {
            matches!(node_ref(action), Some(NotifyStmt(notify)) if notify.payload.is_empty())
        }),
        // EXPLAIN and the six CREATE SCHEMA element types represent empty
        // literal options and arguments as nodes with their own presence.
        _ => false,
    }
}

fn atomic_statements(routine: &protobuf::CreateFunctionStmt) -> Option<&[Node]> {
    // BEGIN ATOMIC has a List containing the statement List (or a null
    // item for an empty body). The single-expression body is a ReturnStmt.
    let NodeRef::List(body) = node_ref(routine.sql_body.as_deref()?)? else {
        return None;
    };
    let NodeRef::List(stmts) = node_ref(body.items.first()?)? else {
        return None;
    };
    Some(&stmts.items)
}

// Scan the routine once, including nested bodies. Each entry is keyed by
// the start of its CREATE token and holds only that body's direct children.
fn atomic_statement_sources<'a>(
    source: &'a str,
    tokens: &[Token],
) -> HashMap<*const u8, Vec<&'a str>> {
    use protobuf::Token as Pg;
    let mut bodies = HashMap::new();
    let mut open: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut start = 0;
    let mut routine_head = false;
    let mut level = top_level_tokens(tokens);
    while let Some((index, token)) = level.next() {
        let word = keyword(token);
        if index == start {
            // The routine grammar accepts END only here as a body closer.
            // CASE ... END and names such as `AS end` are inside a statement.
            if word == Some(Pg::EndP) {
                let Some((head, statements)) = open.pop() else {
                    break;
                };
                bodies.insert(tokens[head].text(source).as_ptr(), statements);
                start = head;
                routine_head = false;
                continue;
            }
            routine_head = starts_create_routine(&tokens[index..]);
        }
        if token.kind == TokenKind::Semicolon {
            if let Some((_, statements)) = open.last_mut() {
                if index > start {
                    if let Some(statement) = source.get(tokens[start].span.start..token.span.start)
                    {
                        statements.push(statement);
                    }
                }
            }
            // Empty statements have no AST node.
            start = index + 1;
        } else if routine_head
            && word == Some(Pg::BeginP)
            && tokens.get(index + 1).and_then(keyword) == Some(Pg::Atomic)
        {
            open.push((start, Vec::new()));
            level.next(); // ATOMIC
            start = index + 2;
            routine_head = false;
        }
    }
    bodies
}

fn starts_create_routine(tokens: &[Token]) -> bool {
    use protobuf::Token as Pg;
    let at = |index| tokens.get(index).and_then(keyword);
    let object = if at(1) == Some(Pg::Or) && at(2) == Some(Pg::Replace) {
        at(3)
    } else {
        at(1)
    };
    at(0) == Some(Pg::Create) && matches!(object, Some(Pg::Function | Pg::Procedure))
}

fn push_rule_actions<'a>(
    actions: &'a [Node],
    source: &'a str,
    tokens: &[Token],
    work: &mut Vec<(&'a Node, &'a str)>,
) {
    use protobuf::Token as Pg;
    let Some(i) = first_top_level_keyword(tokens, Pg::Do) else {
        return;
    };
    let mut body = &tokens[i + 1..];
    if matches!(body.first().and_then(keyword), Some(Pg::Also | Pg::Instead)) {
        body = &body[1..];
    }
    let Some((first, rest)) = body.split_first() else {
        return;
    };
    if first.kind != TokenKind::LParen {
        if let (Some(action), Some(source)) = (actions.first(), source.get(first.span.start..)) {
            work.push((action, source));
        }
        return;
    }

    let mut actions = actions.iter();
    let mut start = 0;
    for (end, token) in top_level_tokens(rest) {
        if matches!(token.kind, TokenKind::Semicolon | TokenKind::RParen) {
            if end > start {
                let Some(action) = actions.next() else {
                    break;
                };
                if let Some(source) = source.get(rest[start].span.start..token.span.start) {
                    work.push((action, source));
                }
            }
            if token.kind == TokenKind::RParen {
                break;
            }
            start = end + 1;
        }
    }
}

fn record_empty_strings(stmt: &Node, tokens: &[Token], empty_strings: &mut EmptyStrings) {
    use protobuf::Token as Pg;
    use NodeRef::*;
    let trailing_string = || tokens.last().is_some_and(is_string);
    let field = |present, name| if present { name } else { "" };
    let fields = match node_ref(stmt) {
        Some(CommentStmt(stmt)) => [
            field(stmt.comment.is_empty() && trailing_string(), "comment"),
            "",
        ],
        Some(SecLabelStmt(stmt)) => [
            field(stmt.label.is_empty() && trailing_string(), "label"),
            field(
                stmt.provider.is_empty() && tokens.get(2).and_then(keyword) == Some(Pg::For),
                "provider",
            ),
        ],
        Some(NotifyStmt(stmt)) => [
            field(stmt.payload.is_empty() && trailing_string(), "payload"),
            "",
        ],
        Some(CopyStmt(stmt)) => [
            field(
                stmt.filename.is_empty() && copy_has_filename(stmt, tokens),
                "filename",
            ),
            "",
        ],
        Some(CreateForeignServerStmt(stmt)) => [
            field(
                stmt.servertype.is_empty() && string_after(tokens, Pg::TypeP, 1),
                "servertype",
            ),
            field(
                stmt.version.is_empty() && string_after(tokens, Pg::VersionP, 1),
                "version",
            ),
        ],
        Some(AlterForeignServerStmt(stmt)) => [
            field(
                stmt.version.is_empty() && string_after(tokens, Pg::VersionP, 1),
                "version",
            ),
            "",
        ],
        Some(AlterEnumStmt(stmt)) => [
            field(
                stmt.old_val.is_empty() && string_after(tokens, Pg::Rename, 2),
                "oldVal",
            ),
            field(
                stmt.new_val_neighbor.is_empty()
                    && (string_after(tokens, Pg::Before, 1) || string_after(tokens, Pg::After, 1)),
                "newValNeighbor",
            ),
        ],
        _ => return,
    };
    if fields != ["", ""] {
        empty_strings.insert(std::ptr::from_ref(stmt), fields);
    }
}

fn copy_has_filename(stmt: &protobuf::CopyStmt, tokens: &[Token]) -> bool {
    use protobuf::Token as Pg;
    // The accepted COPY grammar puts its direction first at this level,
    // after the relation and optional columns or the parenthesized query.
    let direction = if stmt.is_from { Pg::From } else { Pg::To };
    let Some(index) = first_top_level_keyword(tokens, direction) else {
        return false;
    };
    let filename = index + if stmt.is_program { 2 } else { 1 };
    tokens.get(filename).is_some_and(is_string)
}

fn first_top_level_keyword(tokens: &[Token], marker: protobuf::Token) -> Option<usize> {
    top_level_tokens(tokens).find_map(|(index, token)| {
        // A reserved word can also be part of a qualified name, such as s.from.
        let previous = index.checked_sub(1).and_then(|index| tokens.get(index));
        (keyword(token) == Some(marker)
            && previous.is_none_or(|token| token.kind != TokenKind::Dot))
        .then_some(index)
    })
}

fn string_after(tokens: &[Token], marker: protobuf::Token, skip: usize) -> bool {
    top_level_tokens(tokens).any(|(index, token)| {
        keyword(token) == Some(marker) && tokens.get(index + skip).is_some_and(is_string)
    })
}

// Yield outer opening parentheses as statement starts. An unmatched
// closing parenthesis ends a rule action list.
fn top_level_tokens(tokens: &[Token]) -> impl Iterator<Item = (usize, &Token)> {
    let mut depth = 0;
    tokens
        .iter()
        .enumerate()
        .filter(move |(_, token)| match token.kind {
            TokenKind::LParen => {
                depth += 1;
                depth == 1
            }
            TokenKind::RParen if depth > 0 => {
                depth -= 1;
                false
            }
            _ => depth == 0,
        })
}

fn keyword(token: &Token) -> Option<protobuf::Token> {
    match token.kind {
        TokenKind::Keyword { token, .. } => Some(token),
        _ => None,
    }
}

fn is_string(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::StringLiteral
            | TokenKind::EscapeStringLiteral
            | TokenKind::UnicodeStringLiteral
            | TokenKind::DollarQuotedString
    )
}
