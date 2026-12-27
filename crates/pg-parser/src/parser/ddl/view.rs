//! PG17 ViewStmt, CreateAsStmt, and CreateMatViewStmt.

use super::common::{node_of, range_var_node};
use crate::error::{Error, Result};
use crate::parser::Parser;
use crate::protobuf::{
    node, ColumnRef, CommonTableExpr, CreateTableAsStmt, CteMaterialize, IntoClause, LimitOption,
    Node, ObjectType, OnCommitAction, RangeVar, ResTarget, SelectStmt, SetOperation, Token as T,
    ViewCheckOption, ViewStmt, WithClause,
};

impl Parser<'_> {
    /// ViewStmt after CREATE [OR REPLACE] OptTemp. The raw grammar uses
    /// OptTemp here too, including LOCAL/GLOBAL TEMP and UNLOGGED.
    #[inline(never)]
    pub(super) fn parse_create_view(&mut self, persistence: &str, replace: bool) -> Result<Node> {
        let recursive = self.eat_keyword(T::Recursive);
        let view_token = self.peek().ok_or_else(|| self.syntax(None))?;
        self.expect_kw(T::View)?;
        let mut view = self.parse_qualified_name()?;
        view.relpersistence = persistence.into();
        let aliases = if recursive {
            self.parse_column_list()?
        } else {
            self.parse_opt_column_list()?
        };
        let options = self.parse_opt_reloptions()?;
        self.expect_kw(T::As)?;
        let mut query = self.read_query_before_with()?;
        let with_check_option = self.read_view_check_option(recursive)?;
        self.finish_stmt()?;
        if recursive {
            self.checked_height(view_token, self.height + 2)?;
            query = recursive_view_select(&view.relname, &aliases, query);
        }
        Ok(node_of(node::Node::ViewStmt(Box::new(ViewStmt {
            view: Some(view),
            aliases,
            query: Some(query),
            replace,
            options,
            with_check_option: with_check_option.into(),
        }))))
    }

    fn read_view_check_option(&mut self, recursive: bool) -> Result<ViewCheckOption> {
        let Some(with) = self.peek().filter(|_| self.at_keyword(T::With)) else {
            return Ok(ViewCheckOption::NoCheckOption);
        };
        self.bump();
        let check = if self.eat_keyword(T::Local) {
            ViewCheckOption::LocalCheckOption
        } else {
            self.eat_keyword(T::Cascaded);
            ViewCheckOption::CascadedCheckOption
        };
        self.expect_kw(T::Check)?;
        self.expect_kw(T::Option)?;
        if recursive {
            return Err(Error::Syntax {
                message: "WITH CHECK OPTION not supported on recursive views".into(),
                offset: with.span.start,
            });
        }
        Ok(check)
    }

    /// The target shared by CREATE TABLE and CREATE TABLE AS.
    pub(super) fn read_table_target(&mut self, persistence: &str) -> Result<(RangeVar, bool)> {
        let if_not_exists = self.parse_opt_if_not_exists()?;
        let mut relation = self.parse_qualified_name()?;
        relation.relpersistence = persistence.into();
        Ok((relation, if_not_exists))
    }

    /// CREATE [UNLOGGED] MATERIALIZED VIEW at MATERIALIZED.
    #[inline(never)]
    pub(super) fn parse_create_matview(&mut self, persistence: &str) -> Result<Node> {
        let stmt = self.read_create_matview(persistence)?;
        self.finish_stmt()?;
        Ok(*stmt)
    }

    #[inline(never)]
    fn read_create_matview(&mut self, persistence: &str) -> Result<Box<Node>> {
        self.expect_kw(T::Materialized)?;
        self.expect_kw(T::View)?;
        let (rel, if_not_exists) = self.read_table_target(persistence)?;
        self.read_create_as(rel, if_not_exists, ObjectType::ObjectMatview)
    }

    #[inline(never)]
    pub(super) fn read_create_table_as(
        &mut self,
        rel: RangeVar,
        if_not_exists: bool,
    ) -> Result<Box<Node>> {
        self.read_create_as(rel, if_not_exists, ObjectType::ObjectTable)
    }

    /// The CREATE forms allowed under EXPLAIN. Ordinary CREATE TABLE and
    /// other CREATE statements are outside ExplainableStmt.
    #[inline(never)]
    pub(super) fn read_explain_create(&mut self) -> Result<Box<Node>> {
        let head = self.read_create_head();
        let persistence = head.persistence.unwrap_or("p");
        match head.object {
            Some(T::Table) if !head.or_replace => {
                self.bump();
                let (rel, if_not_exists) = self.read_table_target(persistence)?;
                self.read_create_table_as(rel, if_not_exists)
            }
            Some(T::Materialized) if !head.or_replace && persistence != "t" => {
                self.read_create_matview(persistence)
            }
            _ => Err(self.syntax(self.peek())),
        }
    }

    #[inline(never)]
    fn read_create_as(
        &mut self,
        rel: RangeVar,
        if_not_exists: bool,
        objtype: ObjectType,
    ) -> Result<Box<Node>> {
        let matview = objtype == ObjectType::ObjectMatview;
        let mut into = self.read_create_as_target(rel, matview)?;
        self.expect_kw(T::As)?;
        let query = if !matview && self.at_keyword(T::Execute) {
            self.read_execute()?
        } else {
            self.read_query_before_with()?
        };
        into.skip_data = self.read_skip_data()?;
        Ok(Box::new(node_of(node::Node::CreateTableAsStmt(Box::new(
            CreateTableAsStmt {
                query: Some(query),
                into: Some(into),
                objtype: objtype.into(),
                is_select_into: false,
                if_not_exists,
            },
        )))))
    }

    /// WITH CHECK OPTION and WITH [NO] DATA end this SELECT at its own depth.
    #[inline(never)]
    fn read_query_before_with(&mut self) -> Result<Box<Node>> {
        let outer = self.query_with_suffix.replace(self.depth);
        let query = self.read_query();
        self.query_with_suffix = outer;
        query
    }

    fn read_create_as_target(&mut self, rel: RangeVar, matview: bool) -> Result<Box<IntoClause>> {
        let col_names = self.parse_opt_column_list()?;
        let access_method = self.table_access_method_clause()?;
        let (options, on_commit) = if matview {
            (self.parse_opt_reloptions()?, OnCommitAction::OncommitNoop)
        } else {
            (self.table_opt_with()?, self.table_on_commit_option()?)
        };
        let table_space_name = if self.eat_keyword(T::Tablespace) {
            self.parse_col_id()?
        } else {
            String::new()
        };
        Ok(Box::new(IntoClause {
            rel: Some(rel),
            col_names,
            access_method,
            options,
            on_commit: on_commit.into(),
            table_space_name,
            ..IntoClause::default()
        }))
    }

    /// opt_with_data: the AST stores only the WITH NO DATA case.
    pub(super) fn read_skip_data(&mut self) -> Result<bool> {
        if !self.eat_keyword(T::With) {
            return Ok(false);
        }
        let skip_data = self.eat_keyword(T::No);
        self.expect_kw(T::DataP)?;
        Ok(skip_data)
    }
}

/// makeRecursiveViewSelect builds WITH RECURSIVE name(aliases) AS (query)
/// SELECT aliases FROM name, using -1 for every synthetic location.
#[inline(never)]
fn recursive_view_select(relname: &str, aliases: &[Node], query: Box<Node>) -> Box<Node> {
    let cte = CommonTableExpr {
        ctename: relname.into(),
        aliascolnames: aliases.to_vec(),
        ctematerialized: CteMaterialize::Default.into(),
        ctequery: Some(query),
        location: -1,
        ..CommonTableExpr::default()
    };
    let target_list = aliases
        .iter()
        .map(|name| {
            node_of(node::Node::ResTarget(Box::new(ResTarget {
                val: Some(Box::new(node_of(node::Node::ColumnRef(ColumnRef {
                    fields: vec![name.clone()],
                    location: -1,
                })))),
                location: -1,
                ..ResTarget::default()
            })))
        })
        .collect();
    let from = RangeVar {
        relname: relname.into(),
        relpersistence: "p".into(),
        inh: true,
        location: -1,
        ..RangeVar::default()
    };
    Box::new(node_of(node::Node::SelectStmt(Box::new(SelectStmt {
        with_clause: Some(WithClause {
            recursive: true,
            ctes: vec![node_of(node::Node::CommonTableExpr(Box::new(cte)))],
            location: -1,
        }),
        target_list,
        from_clause: vec![range_var_node(from)],
        op: SetOperation::SetopNone.into(),
        limit_option: LimitOption::Default.into(),
        ..SelectStmt::default()
    }))))
}
