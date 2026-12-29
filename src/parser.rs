use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    file_name: String,
    /// The text the tokens came from, when the parser is given it: an `assert` keeps its
    /// condition as written.
    source: Option<String>,
    /// The start and end of each expression written in parentheses of its own, `(a | b)`:
    /// the tree keeps no node for them, and the formatter writes them back from this.
    parens: Vec<(usize, usize)>,
    /// `ModuleAst::embeds`.
    embeds: Vec<(String, Span)>,
    /// Whether this is inside the body of a function, a test or a benchmark, which alone can be
    /// left: not in a variable's first value or a field's default.
    in_body: bool,
    /// The `[`s that were read as the start of type arguments and are none. A `[` in one of them is not read so again
    /// each time the outer one is, or a few dozen in each other would take for ever (BUG 884).
    no_types: crate::quick::HashSet<usize>,
}

/// Leave out what is only for the tests of a file nobody tests here: tests, benches, and a `test fn` or `test use`. None
/// of it is parsed, and nothing is loaded for its sake. What is not written as one of those is, or does not close, is
/// left for the parser to tell of; any other `test` item is parsed, and goes after.
pub fn leave_tests_out(tokens: &mut Vec<Token>) {
    let end = |at: usize| -> Option<usize> {
        let word = |w: &str| matches!(&tokens[at].kind, TokenKind::Ident(s) if s == w);
        let next = &tokens.get(at + 1)?.kind;
        let is_use = match next {
            TokenKind::Str(_) if word("test") || word("bench") => false,
            TokenKind::Fn if word("test") => false,
            TokenKind::Use if word("test") => true,
            _ => return None,
        };
        let mut depth = 0usize;
        for (i, t) in tokens.iter().enumerate().skip(at) {
            match t.kind {
                TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => depth = depth.checked_sub(1)?,
                TokenKind::RBrace => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return (!is_use).then_some(i + 1);
                    }
                }
                TokenKind::Newline if depth == 0 => return is_use.then_some(i),
                TokenKind::Eof => return None,
                _ => {}
            }
        }
        None
    };
    let mut out = Vec::new();
    let (mut at, mut depth, mut starts) = (0, 0usize, true);
    while let Some(t) = tokens.get(at) {
        if starts && let Some(end) = end(at) {
            out.push(at..end);
            at = end;
            starts = false;
            continue;
        }
        match t.kind {
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
            _ => {}
        }
        starts = depth == 0 && matches!(t.kind, TokenKind::Newline);
        at += 1;
    }
    let mut out = out.into_iter().peekable();
    let mut at = 0;
    tokens.retain(|_| {
        while out.next_if(|gone| gone.end <= at).is_some() {}
        let gone = out.peek().is_some_and(|gone| gone.contains(&at));
        at += 1;
        !gone
    });
}

impl Parser {
    pub fn new(tokens: Vec<Token>, file_name: impl Into<String>) -> Self {
        Self {
            tokens,
            pos: 0,
            file_name: file_name.into(),
            source: None,
            parens: Vec::new(),
            embeds: Vec::new(),
            in_body: false,
            no_types: crate::quick::HashSet::default(),
        }
    }

    /// Keep each `assert`'s condition as written, from `source`, the text the tokens came from.
    pub fn with_source(mut self, source: &str) -> Self {
        self.source = Some(source.to_string());
        self
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn span(&self) -> Span {
        self.peek().span
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn skip_newlines(&mut self) {
        while matches!(self.kind(), TokenKind::Newline | TokenKind::Semi) {
            self.advance();
        }
    }

    fn skip_only_newlines(&mut self) {
        while matches!(self.kind(), TokenKind::Newline) {
            self.advance();
        }
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.kind() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, msg: &str) -> Result<Token, Diagnostic> {
        if self.kind() == expected {
            Ok(self.advance())
        } else {
            Err(Diagnostic::new(
                self.span(),
                &self.file_name,
                format!("expected {msg}, found {}", self.kind().spelled()),
            ))
        }
    }

    /// Refuse an operator after the `)` of an `assert`, as in `assert (a + b) == c`.
    fn end_of_assert(&self) -> Result<(), Diagnostic> {
        if Self::binop_prec(self.kind()).is_some() {
            return Err(Diagnostic::new(self.span(), &self.file_name, "`assert` is a call, and all of its condition goes inside its brackets: `assert((a + b) == c)`".to_string()));
        }
        Ok(())
    }

    /// Refuse a `=` after a condition, where a `==` was meant.
    fn refuse_assign(&self) -> Result<(), Diagnostic> {
        if matches!(self.kind(), TokenKind::Eq) {
            return Err(Diagnostic::new(self.span(), &self.file_name, "`=` puts a value in a variable; `==` compares two".to_string()));
        }
        Ok(())
    }

    /// The error for a `]` that directly follows its `[`, where types are wanted between them.
    fn empty_brackets(&self, instead: String) -> Diagnostic {
        Diagnostic::new(self.peek().span, &self.file_name, format!("nothing between the brackets: {instead}"))
    }

    /// The name something is declared by, to be asked for by it: not `_`.
    fn expect_name(&mut self, msg: &str) -> Result<(String, Span), Diagnostic> {
        let (name, span) = self.expect_ident(msg)?;
        self.no_discard(&name, span, "give it a name to ask for it by")?;
        Ok((name, span))
    }

    /// `_` is where a name could stand and what comes there is not wanted, so nothing is called by it.
    fn no_discard(&self, name: &str, span: Span, instead: &str) -> Result<(), Diagnostic> {
        if name != "_" {
            return Ok(());
        }
        Err(Diagnostic::new(span, &self.file_name, format!("`_` is not a name: it stands for what is not wanted; {instead}")))
    }

    fn expect_ident(&mut self, msg: &str) -> Result<(String, Span), Diagnostic> {
        let tok = self.peek().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.advance();
            Ok((name, tok.span))
        } else if let Some(word) = crate::lexer::Lexer::reserved_word(&tok.kind) {
            // `var ok = true`: the word is the language's, not a name.
            Err(Diagnostic::new(
                tok.span,
                &self.file_name,
                format!("expected {msg}, found `{word}`, a reserved word, which cannot be a name; choose another (`{word}_` or a longer name)"),
            ))
        } else {
            Err(Diagnostic::new(
                tok.span,
                &self.file_name,
                format!("expected {msg}, found {}", tok.kind.spelled()),
            ))
        }
    }

    pub fn parse_module(mut self) -> Result<ModuleAst, Diagnostic> {
        self.parse_module_here()
    }

    /// The module, and the start and end of each expression written in parentheses of its own.
    pub fn parse_module_with_parens(mut self) -> Result<(ModuleAst, Vec<(usize, usize)>), Diagnostic> {
        let module = self.parse_module_here()?;
        Ok((module, std::mem::take(&mut self.parens)))
    }

    fn parse_module_here(&mut self) -> Result<ModuleAst, Diagnostic> {
        self.parse_items().map_err(|mut told| {
            told.message += &uneven_braces(&self.tokens[..=self.pos.min(self.tokens.len() - 1)]);
            told
        })
    }

    fn parse_items(&mut self) -> Result<ModuleAst, Diagnostic> {
        let mut items = Vec::new();
        let mut snodes: Vec<SnodeDecl> = Vec::new();
        let mut extern_blocks: Vec<ExternBlockDecl> = Vec::new();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::Eof) {
            let offset = usize::from(matches!(self.kind(), TokenKind::Up));
            let is_snode = matches!(&self.peek_at(offset).kind, TokenKind::Ident(s) if s == "snode");
            if is_snode {
                self.parse_snode(&mut items, &mut snodes)?;
            } else if self.at_extern_block(offset) {
                self.parse_extern_block(&mut items, &mut extern_blocks)?;
            } else {
                items.push(self.parse_item()?);
            }
            self.skip_newlines();
        }
        Ok(ModuleAst { items, snodes, extern_blocks, embeds: std::mem::take(&mut self.embeds) })
    }

    /// True at `extern "dll" {` or `extern "dll" conv {`, `offset` tokens ahead.
    fn at_extern_block(&self, offset: usize) -> bool {
        if !matches!(self.peek_at(offset).kind, TokenKind::Extern)
            || !matches!(self.peek_at(offset + 1).kind, TokenKind::Str(_))
        {
            return false;
        }
        match &self.peek_at(offset + 2).kind {
            TokenKind::LBrace => true,
            TokenKind::Ident(_) => matches!(self.peek_at(offset + 3).kind, TokenKind::LBrace),
            _ => false,
        }
    }

    /// The calling convention named after `extern` (and after the library name of a
    /// declaration): `win64`, `com`, or none for the platform C convention.
    fn parse_conv(&mut self) -> Result<CallConv, Diagnostic> {
        let conv = match self.kind() {
            TokenKind::Ident(s) if s == "win64" => CallConv::Win64,
            TokenKind::Ident(s) if s == "com" => CallConv::Com,
            TokenKind::Ident(s) if s == "sysv64" => {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    "the System V calling convention ('sysv64') is not available for this target",
                ));
            }
            TokenKind::Ident(s) if !matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    format!("unknown calling convention '{s}': expected 'win64', 'com', or none for the platform's C convention"),
                ));
            }
            _ => return Ok(CallConv::C),
        };
        self.advance();
        Ok(conv)
    }

    /// `extern "dll" conv { fn a(...) ... }`: the declarations are flattened into module items
    /// sharing the block's library and convention.
    fn parse_extern_block(
        &mut self,
        items: &mut Vec<Item>,
        blocks: &mut Vec<ExternBlockDecl>,
    ) -> Result<(), Diagnostic> {
        let start = self.span();
        if matches!(self.kind(), TokenKind::Up) {
            return Err(Diagnostic::new(
                start,
                &self.file_name,
                "'up' cannot be applied to an extern block; mark individual declarations with 'up' instead",
            ));
        }
        self.expect(&TokenKind::Extern, "'extern'")?;
        let at = self.span();
        let dll = match self.advance().kind {
            TokenKind::Str(s) => s,
            _ => unreachable!("checked by at_extern_block"),
        };
        self.check_library(&dll, at)?;
        let conv = self.parse_conv()?;
        self.expect(&TokenKind::LBrace, "'{' to open the extern block")?;
        let first = items.len();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            let item_start = self.span();
            let vis = if self.eat(&TokenKind::Up) { Visibility::Up } else { Visibility::Local };
            let kind = match self.kind() {
                TokenKind::Fn => self.parse_extern_fn_rest(dll.clone(), conv)?,
                TokenKind::Var => self.parse_extern_var_rest(dll.clone())?,
                _ => {
                    return Err(Diagnostic::new(
                        self.span(),
                        &self.file_name,
                        "an extern block may only contain 'fn' and 'var' declarations",
                    ));
                }
            };
            let end = self.tokens[self.pos.saturating_sub(1)].span;
            items.push(Item { vis, kind, span: item_start.merge(end), snode: None, test_only: false });
            self.skip_newlines();
        }
        let close = self.expect(&TokenKind::RBrace, "'}' to close the extern block")?;
        blocks.push(ExternBlockDecl { dll, conv, span: start.merge(close.span), members: first..items.len() });
        Ok(())
    }

    /// Flatten the group's functions into module items and retain their shared boundary.
    fn parse_snode(
        &mut self,
        items: &mut Vec<Item>,
        snodes: &mut Vec<SnodeDecl>,
    ) -> Result<(), Diagnostic> {
        let start = self.span();
        if matches!(self.kind(), TokenKind::Up) {
            return Err(Diagnostic::new(
                start,
                &self.file_name,
                "'up' cannot be applied to an snode; mark individual member functions with 'up' instead",
            ));
        }
        self.advance(); // contextual keyword at the start of a declaration
        let (name, name_span) = self.expect_name("snode name")?;
        if snodes.iter().any(|s| s.name == name) {
            return Err(Diagnostic::new(
                name_span,
                &self.file_name,
                format!("duplicate snode '{name}' in this module"),
            ));
        }
        self.skip_only_newlines();
        self.expect(&TokenKind::LBrace, "'{' after snode name")?;
        let idx = snodes.len();
        let first = items.len();
        let mut member_names = crate::quick::HashSet::default();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.kind(), TokenKind::Ident(s) if s == "snode") {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    "snodes cannot be nested",
                ));
            }
            let mut item = self.parse_item()?;
            if item.test_only {
                return Err(Diagnostic::new(
                    item.span,
                    &self.file_name,
                    format!("snode '{name}' holds the module's functions; a `test` function goes outside it"),
                ));
            }
            let ItemKind::FnDef { name: member, .. } = &item.kind else {
                return Err(Diagnostic::new(
                    item.span,
                    &self.file_name,
                    format!("snode '{name}' may only contain 'fn' definitions"),
                ));
            };
            if !member_names.insert(member.clone()) {
                return Err(Diagnostic::new(item.span, &self.file_name,
                    format!("duplicate function '{member}' in snode '{name}'")));
            }
            item.snode = Some(idx);
            items.push(item);
            self.skip_newlines();
        }
        let close = self.expect(&TokenKind::RBrace, "'}' to close snode")?;
        snodes.push(SnodeDecl {
            name,
            name_span,
            span: start.merge(close.span),
            members: first..items.len(),
        });
        Ok(())
    }

    fn parse_item(&mut self) -> Result<Item, Diagnostic> {
        let start = self.span();
        // `test` before an item, not before a test's name: the item is part of the file's tests
        // (REFERENCE.md §11), which nothing imports.
        let test_only = matches!(self.kind(), TokenKind::Ident(s) if s == "test")
            && !matches!(self.peek_at(1).kind, TokenKind::Str(_));
        if test_only {
            self.advance(); // "test"
            if matches!(self.kind(), TokenKind::Up) {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    "a `test` item belongs to the file's tests, which nothing imports: it cannot be `up`",
                ));
            }
            if !matches!(self.kind(), TokenKind::Use | TokenKind::Fn | TokenKind::Type | TokenKind::Let | TokenKind::Var | TokenKind::Threadlocal | TokenKind::Extern) {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    "`test` goes before a test's name (`test \"name\" { }`) or before an item only the file's tests use: `use`, `fn`, `type`, `let`, `var` or `extern`",
                ));
            }
        }
        let vis = if self.eat(&TokenKind::Up) {
            Visibility::Up
        } else {
            Visibility::Local
        };

        if vis == Visibility::Up
            && let TokenKind::Ident(s) = self.kind()
            && match self.peek_at(1).kind {
                TokenKind::Str(_) => s == "test" || s == "bench",
                TokenKind::LParen => s == "assert",
                _ => false,
            }
        {
            let said = format!("`up` hands an item on to the files that import this one, and `{s}` gives them nothing: leave out the `up`");
            return Err(Diagnostic::new(self.span(), &self.file_name, said));
        }

        let kind = match self.kind() {
            TokenKind::Use => self.parse_use()?,
            TokenKind::Extern if matches!(self.peek_at(1).kind, TokenKind::Str(_)) => self.parse_extern()?,
            TokenKind::Extern => {
                // `extern [conv] fn name(...) { ... }`: a Strata function compiled in a
                // foreign calling convention.
                self.advance();
                let conv = self.parse_conv()?;
                self.parse_fn_def_with(conv)?
            }
            TokenKind::Type => self.parse_type_def()?,
            TokenKind::Fn => self.parse_fn_def()?,
            TokenKind::Let => self.parse_global(false, false)?,
            TokenKind::Var => self.parse_global(true, false)?,
            TokenKind::Threadlocal => {
                self.advance(); // "threadlocal"
                if !matches!(self.kind(), TokenKind::Var) {
                    return Err(Diagnostic::new(
                        self.span(),
                        &self.file_name,
                        "`threadlocal` goes before a module-level `var`: a `let` is the same on every thread".to_string(),
                    ));
                }
                self.parse_global(true, true)?
            }
            TokenKind::Ident(s)
                if crate::builtins::global_named(s).is_some_and(|d| d.op == crate::builtins::Builtin::Assert)
                    && matches!(self.peek_at(1).kind, TokenKind::LParen) =>
            {
                self.advance(); // "assert"
                self.advance(); // '('
                self.skip_only_newlines();
                let cond = self.parse_expr(true)?;
                self.skip_only_newlines();
                self.expect(&TokenKind::RParen, "')'")?;
                self.end_of_assert()?;
                ItemKind::Assert { cond }
            }
            TokenKind::Ident(s) if (s == "test" || s == "bench") && matches!(self.peek_at(1).kind, TokenKind::Str(_)) => {
                let bench = s == "bench";
                self.advance(); // "test" or "bench"
                let name = match self.advance().kind {
                    TokenKind::Str(n) => n,
                    _ => unreachable!(),
                };
                // `expects panic("text")`: the test must stop the program, saying `text`.
                let expects = if !bench && matches!(self.kind(), TokenKind::Ident(w) if w == "expects") {
                    self.advance(); // "expects"
                    let shape = "after `expects`, write `panic(\"text\")`: the test passes if it stops the program with a message containing the text";
                    if !matches!(self.kind(), TokenKind::Ident(w) if w == "panic") || !matches!(self.peek_at(1).kind, TokenKind::LParen) {
                        return Err(Diagnostic::new(self.span(), &self.file_name, shape));
                    }
                    self.advance(); // "panic"
                    self.advance(); // '('
                    let text = match self.kind().clone() {
                        TokenKind::Str(text) => text,
                        _ => return Err(Diagnostic::new(self.span(), &self.file_name, shape)),
                    };
                    self.advance();
                    self.expect(&TokenKind::RParen, "')'")?;
                    Some(text)
                } else {
                    None
                };
                self.skip_only_newlines();
                let body = self.parse_body()?;
                ItemKind::TestDef { name, expects, bench, body }
            }
            other => {
                let items = ["use", "extern", "type", "fn", "snode", "let", "var", "test", "bench", "assert"];
                let near = match other {
                    TokenKind::Ident(name) => crate::sema::did_you_mean(name, items.into_iter().chain(["up"])),
                    _ => String::new(),
                };
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    format!("expected top-level item ({}), found {}{near}", items.join(", "), other.spelled()),
                ));
            }
        };
        // A choice looks past the end of its line for one more variant.
        let end = self.tokens[..self.pos].iter().rev().find(|t| !matches!(t.kind, TokenKind::Newline)).map_or(start, |t| t.span);
        Ok(Item {
            vis,
            kind,
            span: start.merge(end),
            snode: None,
            test_only,
        })
    }

    fn parse_use(&mut self) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Use, "'use'")?;
        let mut path = Vec::new();
        let (first, _) = self.expect_ident("module path")?;
        path.push(first);
        while self.eat(&TokenKind::Dot) {
            let (seg, _) = self.expect_ident("path segment")?;
            path.push(seg);
        }
        let alias = if self.eat(&TokenKind::As) {
            let (a, _) = self.expect_name("alias name")?;
            Some(a)
        } else {
            None
        };
        Ok(ItemKind::Use { path, alias })
    }

    fn parse_extern(&mut self) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Extern, "'extern'")?;
        let at = self.span();
        let dll = match self.advance().kind {
            TokenKind::Str(s) => s,
            other => {
                return Err(Diagnostic::new(
                    self.span(),
                    &self.file_name,
                    format!("expected DLL name string after 'extern', found {}", other.spelled()),
                ));
            }
        };
        self.check_library(&dll, at)?;
        let conv_span = self.span();
        let conv = self.parse_conv()?;
        if matches!(self.kind(), TokenKind::Var) {
            if conv != CallConv::C {
                return Err(Diagnostic::new(
                    conv_span,
                    &self.file_name,
                    "a calling convention applies to functions, not to imported data",
                ));
            }
            return self.parse_extern_var_rest(dll);
        }
        self.parse_extern_fn_rest(dll, conv)
    }

    /// An `extern` names a DLL, or `obj`: a file that is linked into a program is no DLL, and the
    /// program would build and then not start (BUG 407).
    fn check_library(&self, name: &str, span: Span) -> Result<(), Diagnostic> {
        if name.trim().is_empty() || name.contains('\0') {
            return Err(Diagnostic::new(span, &self.file_name, "an `extern` names the DLL its functions are in: `extern \"name.dll\"`"));
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".lib") || lower.ends_with(".obj") {
            return Err(Diagnostic::new(
                span,
                &self.file_name,
                format!("an `extern` names a DLL (`extern \"name.dll\"`), and `{name}` is a file to link: write `extern \"obj\"`, and list the file in `objects` in the package's strata.toml, or build with `strata build FILE --obj` and join the two with `strata link`"),
            ));
        }
        Ok(())
    }

    /// `var name: T` of imported data, after its library name.
    fn parse_extern_var_rest(&mut self, dll: String) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Var, "'var'")?;
        let (name, _) = self.expect_name("imported variable name")?;
        self.expect(&TokenKind::Colon, "':' and the variable's type (imported data has no initializer)")?;
        let ty = self.parse_type()?;
        Ok(ItemKind::ExternVar { dll, name, ty })
    }

    /// `fn name(params) -> ret` of a foreign declaration, after its library and convention.
    fn parse_extern_fn_rest(&mut self, dll: String, conv: CallConv) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Fn, "'fn'")?;
        let (name, _) = self.expect_name("extern function name")?;
        let (params, variadic) = self.parse_extern_param_list()?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };
        Ok(ItemKind::ExternFn {
            dll,
            name,
            params,
            variadic,
            ret,
            conv,
        })
    }

    fn parse_extern_param_list(&mut self) -> Result<(Vec<Param>, bool), Diagnostic> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        let mut variadic = false;
        self.skip_only_newlines();
        if !matches!(self.kind(), TokenKind::RParen) {
            loop {
                self.skip_only_newlines();
                if self.eat(&TokenKind::DotDotDot) {
                    variadic = true;
                    self.skip_only_newlines();
                    let _ = self.eat(&TokenKind::Comma);
                    self.skip_only_newlines();
                    break;
                }
                let (pname, pspan) = self.expect_ident("parameter name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                params.push(Param {
                    name: pname,
                    span: pspan.merge(ty.span),
                    ty,
                });
                self.skip_only_newlines();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_only_newlines();
                if matches!(self.kind(), TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok((params, variadic))
    }

    fn parse_type_params(&mut self) -> Result<Vec<TypeParam>, Diagnostic> {
        let mut params = Vec::new();
        if self.eat(&TokenKind::LBracket) {
            self.skip_only_newlines();
            if matches!(self.kind(), TokenKind::RBracket) {
                return Err(self.empty_brackets("name a type parameter in them, or leave them out".to_string()));
            }
            loop {
                self.skip_only_newlines();
                let (name, span) = self.expect_name("type parameter")?;
                let mut bounds = Vec::new();
                if self.eat(&TokenKind::Colon) {
                    self.skip_only_newlines();
                    bounds.push(self.parse_type()?);
                    loop {
                        self.skip_only_newlines();
                        if !self.eat(&TokenKind::Plus) {
                            break;
                        }
                        self.skip_only_newlines();
                        bounds.push(self.parse_type()?);
                    }
                }
                params.push(TypeParam { name, span, bounds });
                self.skip_only_newlines();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_only_newlines();
                if matches!(self.kind(), TokenKind::RBracket) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "']'")?;
        }
        Ok(params)
    }

    fn parse_type_def(&mut self) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Type, "'type'")?;
        let (name, _) = self.expect_name("type name")?;
        let type_params = self.parse_type_params()?;
        // `type Kind: u32 = | A = 1`: the integer type a choice's values are held in.
        let mut tag = if self.eat(&TokenKind::Colon) { Some(self.parse_type()?) } else { None };
        self.expect(&TokenKind::Eq, "'='")?;
        self.skip_only_newlines();

        let mut layout = RecordLayout::default();
        if matches!(self.kind(), TokenKind::Ident(s) if s == "align")
            && matches!(self.peek_at(1).kind, TokenKind::LParen)
            && matches!(self.peek_at(2).kind, TokenKind::Int(_))
        {
            self.advance();
            self.advance();
            let n = self.advance();
            // A frame is 16-byte aligned, so a local can be placed no stricter than that.
            let TokenKind::Int(value @ (1 | 2 | 4 | 8 | 16)) = n.kind else {
                return Err(Diagnostic::new(n.span, &self.file_name, "expected alignment of 1, 2, 4, 8, or 16 bytes"));
            };
            self.expect(&TokenKind::RParen, "')'")?;
            layout.align = Some(value as usize);
            let record_follows = matches!(self.kind(), TokenKind::LBrace)
                || matches!(&self.kind(), TokenKind::Ident(s) if s == "packed" || s == "union");
            if !record_follows {
                return Err(Diagnostic::new(self.span(), &self.file_name, "expected a record body after 'align(N)'"));
            }
        }
        if matches!(self.kind(), TokenKind::Ident(s) if s == "packed")
            && (matches!(self.peek_at(1).kind, TokenKind::LBrace | TokenKind::LParen)
                || matches!(&self.peek_at(1).kind, TokenKind::Ident(s) if s == "union"))
        {
            self.advance();
            layout.pack = Some(if self.eat(&TokenKind::LParen) {
                let n = self.advance();
                let TokenKind::Int(value @ (1 | 2 | 4 | 8 | 16)) = n.kind else {
                    return Err(Diagnostic::new(n.span, &self.file_name, "expected packing of 1, 2, 4, 8, or 16 bytes"));
                };
                self.expect(&TokenKind::RParen, "')'")?;
                value as usize
            } else { 1 });
        }
        if matches!(self.kind(), TokenKind::Ident(s) if s == "union")
            && matches!(self.peek_at(1).kind, TokenKind::LBrace)
        {
            self.advance();
            layout.overlay = true;
        }
        if layout.pack.is_some() && !matches!(self.kind(), TokenKind::LBrace) {
            return Err(Diagnostic::new(self.span(), &self.file_name, "expected packed record body"));
        }

        let body = if matches!(self.kind(), TokenKind::Ident(s) if s == "interface")
            && matches!(self.peek_at(1).kind, TokenKind::LBrace)
        {
            self.advance(); // consume `interface`
            self.advance(); // consume `{`
            let mut methods = Vec::new();
            self.skip_newlines();
            while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
                let fn_tok = self.expect(&TokenKind::Fn, "'fn'")?;
                let (mname, _) = self.expect_name("interface method name")?;
                self.expect(&TokenKind::LParen, "'('")?;
                let mut params = Vec::new();
                self.skip_only_newlines();
                // Allow optional leading `self` (no type annotation)
                let names_self = matches!(self.kind(), TokenKind::Ident(s) if s == "self")
                    && !matches!(self.peek_at(1).kind, TokenKind::Colon);
                if names_self {
                    self.advance();
                    self.skip_only_newlines();
                    if !matches!(self.kind(), TokenKind::RParen) {
                        self.expect(&TokenKind::Comma, "',' or ')' after `self`")?;
                    }
                    self.skip_only_newlines();
                }
                while !matches!(self.kind(), TokenKind::RParen | TokenKind::Eof) {
                    self.skip_only_newlines();
                    let (pname, pspan) = self.expect_ident("parameter name")?;
                    self.expect(&TokenKind::Colon, "':'")?;
                    let pty = self.parse_type()?;
                    let full_span = pspan.merge(pty.span);
                    params.push(Param {
                        name: pname,
                        ty: pty,
                        span: full_span,
                    });
                    self.skip_only_newlines();
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    self.skip_only_newlines();
                }
                let rp = self.expect(&TokenKind::RParen, "')'")?;
                let mut end_span = rp.span;
                let ret = if self.eat(&TokenKind::Arrow) {
                    let rt = self.parse_type()?;
                    end_span = rt.span;
                    Some(rt)
                } else {
                    None
                };
                methods.push(InterfaceMethod {
                    name: mname,
                    names_self,
                    params,
                    ret,
                    span: fn_tok.span.merge(end_span),
                });
                let _ = self.eat(&TokenKind::Comma);
                self.skip_newlines();
            }
            self.expect(&TokenKind::RBrace, "'}'")?;
            TypeDefBody::Interface(methods)
        } else if matches!(self.kind(), TokenKind::LBrace) {
            self.advance();
            let mut fields = Vec::new();
            self.skip_newlines();
            while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
                let (fname, fspan) = self.expect_ident("field name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                let mut end_span = ty.span;
                // `flags: u32:3`, a bit field, written as C writes one.
                let bits = if matches!(self.kind(), TokenKind::Colon) && matches!(self.peek_at(1).kind, TokenKind::Int(_)) {
                    self.advance();
                    let tok = self.advance();
                    end_span = tok.span;
                    let TokenKind::Int(n) = tok.kind else { unreachable!() };
                    Some(n.clamp(0, u32::MAX as i64) as u32)
                } else {
                    None
                };
                let default = if self.eat(&TokenKind::Eq) {
                    self.skip_only_newlines();
                    let d = self.parse_expr(true)?;
                    end_span = d.span;
                    Some(d)
                } else {
                    None
                };
                fields.push(FieldDef {
                    name: fname,
                    span: fspan.merge(end_span),
                    ty,
                    bits,
                    default,
                });
                self.eat(&TokenKind::Comma);
                self.skip_newlines();
            }
            self.expect(&TokenKind::RBrace, "'}'")?;
            TypeDefBody::Struct {
                layout,
                fields,
            }
        } else if matches!(self.kind(), TokenKind::Pipe) {
            let mut variants = Vec::new();
            while self.eat(&TokenKind::Pipe) {
                self.skip_only_newlines();
                let (vname, vspan) = self.expect_name("variant name")?;
                let mut payload = Vec::new();
                let mut end_span = vspan;
                if self.eat(&TokenKind::LParen) {
                    self.skip_only_newlines();
                    if !matches!(self.kind(), TokenKind::RParen) {
                        loop {
                            self.skip_only_newlines();
                            payload.push(self.parse_type()?);
                            self.skip_only_newlines();
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            self.skip_only_newlines();
                            if matches!(self.kind(), TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let rp = self.expect(&TokenKind::RParen, "')'")?;
                    end_span = rp.span;
                }
                let (mut value, mut text, mut given_span) = (None, None, None);
                if self.eat(&TokenKind::Eq) {
                    let start = self.span();
                    let both = self.eat(&TokenKind::LParen);
                    match self.kind().clone() {
                        TokenKind::Int(_) | TokenKind::UInt(_) | TokenKind::Char(_) | TokenKind::Minus => value = Some(self.parse_pattern_int_value()?),
                        TokenKind::Str(s) if !both => {
                            self.advance();
                            text = Some(s);
                        }
                        other => {
                            let what = if both { "a number and then a text, `= (16, \"busy\")`" } else { "a number, a text or both, `= (16, \"busy\")`" };
                            return Err(Diagnostic::new(self.span(), &self.file_name, format!("a variant is given {what}; found {}", other.spelled())));
                        }
                    }
                    if both {
                        self.expect(&TokenKind::Comma, "',' and the variant's text")?;
                        let TokenKind::Str(s) = self.kind().clone() else {
                            return Err(Diagnostic::new(self.span(), &self.file_name, format!("expected the variant's text after its number, found {}", self.kind().spelled())));
                        };
                        self.advance();
                        text = Some(s);
                        self.expect(&TokenKind::RParen, "')'")?;
                    }
                    given_span = Some(start.merge(self.tokens[self.pos.saturating_sub(1)].span));
                }
                variants.push(VariantDef {
                    name: vname,
                    payload,
                    span: vspan.merge(end_span),
                    value,
                    text,
                    given_span,
                });
                self.skip_only_newlines();
            }
            TypeDefBody::Union(variants, tag.take())
        } else if matches!(self.kind(), TokenKind::Ident(s) if s == "distinct") {
            // `distinct` is a word only here, so a name `distinct` elsewhere still works.
            self.advance();
            TypeDefBody::Distinct(self.parse_type()?)
        } else {
            let ty = self.parse_type()?;
            TypeDefBody::Alias(ty)
        };

        if tag.is_some() {
            return Err(Diagnostic::new(self.span(), &self.file_name, "only a choice has an integer type for its values: `type Kind: u32 = | A = 1 | B = 7`"));
        }
        Ok(ItemKind::TypeDef {
            name,
            type_params,
            body,
        })
    }

    fn parse_param_list(&mut self) -> Result<Vec<Param>, Diagnostic> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        self.skip_only_newlines();
        if !matches!(self.kind(), TokenKind::RParen) {
            loop {
                self.skip_only_newlines();
                let (pname, pspan) = self.expect_ident("parameter name")?;
                self.expect(&TokenKind::Colon, "':'")?;
                let ty = self.parse_type()?;
                if matches!(self.kind(), TokenKind::Eq) {
                    return Err(Diagnostic::new(self.span(), &self.file_name, "a parameter has no value of its own to fall back on; only a record's field may have one".to_string()));
                }
                params.push(Param {
                    name: pname,
                    span: pspan.merge(ty.span),
                    ty,
                });
                self.skip_only_newlines();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_only_newlines();
                if matches!(self.kind(), TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok(params)
    }

    fn parse_fn_def(&mut self) -> Result<ItemKind, Diagnostic> {
        self.parse_fn_def_with(CallConv::Strata)
    }

    fn parse_fn_def_with(&mut self, conv: CallConv) -> Result<ItemKind, Diagnostic> {
        self.expect(&TokenKind::Fn, "'fn'")?;
        let (mut name, _) = self.expect_name("function name")?;
        if self.eat(&TokenKind::Dot) {
            let (method, _) = self.expect_name("method name after '.'")?;
            name = format!("{name}.{method}");
        }
        let type_params = self.parse_type_params()?;
        let params = self.parse_param_list()?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.skip_only_newlines();
        let body = self.parse_body()?;
        Ok(ItemKind::FnDef {
            name,
            type_params,
            params,
            ret,
            body,
            conv,
        })
    }

    fn parse_global(&mut self, mutable: bool, thread_local: bool) -> Result<ItemKind, Diagnostic> {
        self.advance(); // let or var
        let (name, _) = self.expect_name("global variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        self.skip_only_newlines();
        let init = self.parse_expr(true)?;
        Ok(ItemKind::Global {
            mutable,
            thread_local,
            name,
            ty,
            init,
        })
    }

    pub fn parse_type(&mut self) -> Result<TypeExpr, Diagnostic> {
        let base = self.parse_type_atom()?;
        if self.eat(&TokenKind::Bang) {
            let err_ty = self.parse_type_atom()?;
            let span = base.span.merge(err_ty.span);
            Ok(TypeExpr {
                kind: TypeExprKind::ErrorUnion {
                    ok: Box::new(base),
                    err: Box::new(err_ty),
                },
                span,
            })
        } else {
            Ok(base)
        }
    }

    /// Every construct that can hold another of its kind passes through here before it
    /// goes a level deeper, so nesting ends in an error and not in a stack overflow.
    fn guard_depth(&self) -> Result<(), Diagnostic> {
        if crate::stack::nesting_too_deep() {
            return Err(Diagnostic::new(self.span(), &self.file_name, crate::stack::TOO_DEEP));
        }
        Ok(())
    }

    /// The same for a chain built in a loop, which nests one level per link without the
    /// parser itself going any deeper.
    fn guard_chain(&self, links: &mut usize) -> Result<(), Diagnostic> {
        *links += 1;
        if *links > crate::stack::max_chain() {
            return Err(Diagnostic::new(self.span(), &self.file_name, crate::stack::TOO_DEEP));
        }
        Ok(())
    }

    fn parse_type_atom(&mut self) -> Result<TypeExpr, Diagnostic> {
        self.guard_depth()?;
        let start = self.span();
        match self.kind().clone() {
            // A value for a value generic parameter: `64` in `Ring[i64, 64]`, `-1`, `-N`, `true`.
            // Nothing longer, for the index in `a[-b[-c[i]]]` is tried as one at each bracket.
            TokenKind::Int(_) | TokenKind::UInt(_) | TokenKind::True | TokenKind::False => {
                let e = self.parse_primary(false)?;
                Ok(TypeExpr { span: e.span, kind: TypeExprKind::Value(Box::new(e)) })
            }
            TokenKind::Minus => {
                self.advance();
                let mut e = match self.kind() {
                    TokenKind::Int(_) | TokenKind::UInt(_) => self.parse_primary(false)?,
                    _ => {
                        let (name, span) = self.expect_ident("a number or a constant after '-'")?;
                        Expr { kind: ExprKind::Ident(name), span }
                    }
                };
                while matches!(e.kind, ExprKind::Ident(_) | ExprKind::Field { .. }) && self.eat(&TokenKind::Dot) {
                    let (name, at) = self.expect_ident("name after '.'")?;
                    e = Expr { span: e.span.merge(at), kind: ExprKind::Field { base: Box::new(e), name } };
                }
                let span = start.merge(e.span);
                let value = Expr { kind: ExprKind::Unary { op: UnaryOp::Neg, expr: Box::new(e) }, span };
                Ok(TypeExpr { span, kind: TypeExprKind::Value(Box::new(value)) })
            }
            TokenKind::Star => {
                self.advance();
                let inner = self.parse_type_atom()?;
                let span = start.merge(inner.span);
                Ok(TypeExpr {
                    kind: TypeExprKind::Ptr(Box::new(inner)),
                    span,
                })
            }
            TokenKind::Caret => {
                self.advance();
                let inner = self.parse_type_atom()?;
                let span = start.merge(inner.span);
                Ok(TypeExpr { kind: TypeExprKind::Row(Box::new(inner)), span })
            }
            TokenKind::Question => {
                self.advance();
                let inner = self.parse_type_atom()?;
                let span = start.merge(inner.span);
                Ok(TypeExpr { kind: TypeExprKind::Optional(Box::new(inner)), span })
            }
            TokenKind::LBracket => {
                self.advance();
                if self.eat(&TokenKind::RBracket) {
                    let elem = self.parse_type_atom()?;
                    let span = start.merge(elem.span);
                    Ok(TypeExpr {
                        kind: TypeExprKind::Slice(Box::new(elem)),
                        span,
                    })
                } else {
                    let len_expr = self.parse_expr(false)?;
                    let len = match &len_expr.kind {
                        ExprKind::Int(n) if *n >= 0 => ArrayLen::Lit(*n as usize),
                        _ => ArrayLen::Expr(Box::new(len_expr)),
                    };
                    self.expect(&TokenKind::RBracket, "']'")?;
                    let elem = self.parse_type_atom()?;
                    let span = start.merge(elem.span);
                    Ok(TypeExpr {
                        kind: TypeExprKind::Array {
                            len,
                            elem: Box::new(elem),
                        },
                        span,
                    })
                }
            }
            TokenKind::LParen => {
                self.advance();
                self.skip_only_newlines();
                let first = self.parse_type()?;
                self.skip_only_newlines();
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    self.skip_only_newlines();
                    if !matches!(self.kind(), TokenKind::RParen) {
                        loop {
                            self.skip_only_newlines();
                            elems.push(self.parse_type()?);
                            self.skip_only_newlines();
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            self.skip_only_newlines();
                            if matches!(self.kind(), TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let rp = self.expect(&TokenKind::RParen, "')'")?;
                    Ok(TypeExpr {
                        kind: TypeExprKind::Tuple(elems),
                        span: start.merge(rp.span),
                    })
                } else {
                    self.expect(&TokenKind::RParen, "')'")?;
                    Ok(first)
                }
            }
            TokenKind::Fn | TokenKind::Extern => {
                // `fn(...)` is a Strata function; `extern [conv] fn(...)` a foreign one.
                let conv = if self.eat(&TokenKind::Extern) { self.parse_conv()? } else { CallConv::Strata };
                self.expect(&TokenKind::Fn, "'fn'")?;
                self.expect(&TokenKind::LParen, "'('")?;
                let mut params = Vec::new();
                let mut variadic = false;
                self.skip_only_newlines();
                if !matches!(self.kind(), TokenKind::RParen) {
                    loop {
                        self.skip_only_newlines();
                        if matches!(self.kind(), TokenKind::DotDotDot) {
                            if !conv.is_foreign() {
                                return Err(Diagnostic::new(
                                    self.span(),
                                    &self.file_name,
                                    "only a foreign function type ('extern fn') can be variadic",
                                ));
                            }
                            self.advance();
                            variadic = true;
                            self.skip_only_newlines();
                            let _ = self.eat(&TokenKind::Comma);
                            self.skip_only_newlines();
                            break;
                        }
                        params.push(self.parse_type()?);
                        self.skip_only_newlines();
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        self.skip_only_newlines();
                        if matches!(self.kind(), TokenKind::RParen) {
                            break;
                        }
                    }
                }
                let rp = self.expect(&TokenKind::RParen, "')'")?;
                let mut end = rp.span;
                let ret = if self.eat(&TokenKind::Arrow) {
                    let r = self.parse_type()?;
                    end = r.span;
                    Some(Box::new(r))
                } else {
                    None
                };
                Ok(TypeExpr {
                    kind: TypeExprKind::Fn { params, ret, conv, variadic },
                    span: start.merge(end),
                })
            }
            TokenKind::Ident(first) => {
                self.advance();
                let mut end = start;
                let (module, name) = if self.eat(&TokenKind::Dot) {
                    let (n, nspan) = self.expect_ident("type name")?;
                    end = nspan;
                    (Some(first), n)
                } else {
                    (None, first)
                };
                let mut args = Vec::new();
                if self.eat(&TokenKind::LBracket) {
                    self.skip_only_newlines();
                    if matches!(self.kind(), TokenKind::RBracket) {
                        // `i64[]` is how other languages write a slice, and was read as an `i64`.
                        let whole = module.map_or(name.clone(), |m| format!("{m}.{name}"));
                        return Err(self.empty_brackets(format!("a slice of `{whole}` is written `[]{whole}`")));
                    }
                    loop {
                        self.skip_only_newlines();
                        args.push(self.parse_type()?);
                        self.skip_only_newlines();
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        self.skip_only_newlines();
                        if matches!(self.kind(), TokenKind::RBracket) {
                            break;
                        }
                    }
                    if matches!(self.kind(), TokenKind::Plus | TokenKind::Minus | TokenKind::Star | TokenKind::Slash | TokenKind::Percent) {
                        return Err(Diagnostic::new(self.span(), &self.file_name, crate::ast::NOT_WORKED_OUT_IN_BRACKETS));
                    }
                    let rb = self.expect(&TokenKind::RBracket, "']'")?;
                    end = rb.span;
                }
                Ok(TypeExpr {
                    kind: TypeExprKind::Named { module, name, args },
                    span: start.merge(end),
                })
            }
            other => Err(Diagnostic::new(
                start,
                &self.file_name,
                format!("expected type, found {}", other.spelled()),
            )),
        }
    }

    fn parse_block(&mut self) -> Result<Block, Diagnostic> {
        let start = self.expect(&TokenKind::LBrace, "'{'")?.span;
        let mut stmts = Vec::new();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        stmts.shrink_to_fit();
        Ok(Block {
            stmts,
            span: start.merge(end),
        })
    }

    /// Read `block`, a branch of an `if` or `match` expression (`what`), as a value: its
    /// statements, then its last line as the value. A block of one expression is that
    /// expression, exactly as before blocks were allowed there. A block may leave instead, by
    /// its last statement.
    fn block_value(&self, block: Block, what: &str) -> Result<Expr, Diagnostic> {
        block_value(&self.file_name, block, what)
    }

    /// Whether a statement that leaves is next: `return`, `break`, `continue`, `panic(..)` or
    /// `unreachable()`.
    fn at_leaving(&self) -> bool {
        match self.kind() {
            TokenKind::Return | TokenKind::Break | TokenKind::Continue => true,
            TokenKind::Ident(s) => {
                matches!(self.peek_at(1).kind, TokenKind::LParen)
                    && crate::builtins::global_named(s)
                        .is_some_and(|d| matches!(d.op, crate::builtins::Builtin::Panic | crate::builtins::Builtin::Unreachable))
            }
            _ => false,
        }
    }

    /// A branch written without braces that only leaves: `=> return err(e)`, `catch break`.
    fn parse_leaving(&mut self, allow_struct_lit: bool) -> Result<Block, Diagnostic> {
        let st = if matches!(self.kind(), TokenKind::Return) { self.parse_return(allow_struct_lit)? } else { self.parse_stmt()? };
        let span = st.span;
        Ok(Block { stmts: vec![st], span })
    }

    /// Parse what a function, a test or a benchmark runs.
    fn parse_body(&mut self) -> Result<Block, Diagnostic> {
        let outer = std::mem::replace(&mut self.in_body, true);
        let body = self.parse_block();
        self.in_body = outer;
        body
    }

    /// Refuse a statement that leaves (`what`) where there is no function to leave.
    fn in_a_body(&self, what: &str) -> Result<(), Diagnostic> {
        if self.in_body { Ok(()) } else { Err(Diagnostic::new(self.span(), &self.file_name, format!("`{what}` outside a function"))) }
    }

    fn parse_return(&mut self, allow_struct_lit: bool) -> Result<Stmt, Diagnostic> {
        self.in_a_body("return")?;
        let start = self.advance().span;
        let val = match self.kind() {
            TokenKind::Newline | TokenKind::Semi | TokenKind::RBrace | TokenKind::Eof => None,
            // The end of an arm, of an argument, of what is in parentheses or brackets, of a guard, of
            // where a range starts.
            TokenKind::Comma | TokenKind::RParen | TokenKind::RBracket | TokenKind::FatArrow | TokenKind::DotDot | TokenKind::DotDotEq => None,
            TokenKind::LBrace if !allow_struct_lit => None,
            _ => Some(self.parse_expr(allow_struct_lit)?),
        };
        let end = val.as_ref().map(|e| e.span).unwrap_or(start);
        Ok(Stmt { kind: StmtKind::Return(val), span: start.merge(end) })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        self.guard_depth()?;
        let start = self.span();
        match self.kind() {
            TokenKind::Let => self.parse_let_stmt(false),
            TokenKind::Var => self.parse_let_stmt(true),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::Ident(s) if s == "while" && matches!(self.peek_at(1).kind, TokenKind::Let | TokenKind::Var) => {
                self.advance();
                Err(self.refuse_let().expect_err("a `let` or a `var` is next"))
            }
            TokenKind::Loop => self.parse_loop_stmt(None, start),
            TokenKind::Label(lbl) => {
                let lbl = lbl.clone();
                self.advance();
                self.expect(&TokenKind::Colon, "':' after loop label")?;
                self.parse_loop_stmt(Some(lbl), start)
            }
            TokenKind::Match => self.parse_match_stmt(),
            TokenKind::Defer | TokenKind::ErrDefer => {
                let on_error = matches!(self.kind(), TokenKind::ErrDefer);
                self.advance();
                let inner = if matches!(self.kind(), TokenKind::LBrace) {
                    let b = self.parse_block()?;
                    Stmt {
                        span: b.span,
                        kind: StmtKind::Block(b),
                    }
                } else {
                    self.parse_stmt()?
                };
                let span = start.merge(inner.span);
                let kind = if on_error { StmtKind::ErrDefer(Box::new(inner)) } else { StmtKind::Defer(Box::new(inner)) };
                Ok(Stmt { kind, span })
            }
            TokenKind::Return => self.parse_return(true),
            TokenKind::Break => {
                self.in_a_body("break")?;
                self.advance();
                let (label, end) = if let TokenKind::Label(lbl) = self.kind().clone() {
                    let sp = self.span();
                    self.advance();
                    (Some(lbl), sp)
                } else {
                    (None, start)
                };
                Ok(Stmt {
                    kind: StmtKind::Break(label),
                    span: start.merge(end),
                })
            }
            TokenKind::Continue => {
                self.in_a_body("continue")?;
                self.advance();
                let (label, end) = if let TokenKind::Label(lbl) = self.kind().clone() {
                    let sp = self.span();
                    self.advance();
                    (Some(lbl), sp)
                } else {
                    (None, start)
                };
                Ok(Stmt {
                    kind: StmtKind::Continue(label),
                    span: start.merge(end),
                })
            }
            TokenKind::LBrace => {
                let b = self.parse_block()?;
                Ok(Stmt {
                    span: b.span,
                    kind: StmtKind::Block(b),
                })
            }
            TokenKind::Ident(s)
                if crate::builtins::global_named(s).is_some_and(|d| d.op == crate::builtins::Builtin::Assert)
                    && matches!(self.peek_at(1).kind, TokenKind::LParen) =>
            {
                self.advance(); // "assert"
                self.advance(); // '('
                // The condition's text runs from its first token to the end of its last, so
                // parentheses around either end, which its span leaves out, are kept. Line ends
                // may come inside the parentheses, as in a call.
                self.skip_only_newlines();
                let first = self.span().start();
                let cond = self.parse_expr(true)?;
                let last = self.tokens[..self.pos]
                    .iter()
                    .rev()
                    .find(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Semi))
                    .map_or(cond.span.end(), |t| t.span.end())
                    .max(cond.span.end());
                let written = self.source.as_deref().and_then(|src| {
                    let first = first.min(cond.span.start());
                    src.get(first..last).map(|text| (text.to_string(), first))
                });
                let mut message = Vec::new();
                self.skip_only_newlines();
                while self.eat(&TokenKind::Comma) {
                    self.skip_only_newlines();
                    if matches!(self.kind(), TokenKind::RParen) {
                        break;
                    }
                    message.push(self.parse_expr(true)?);
                    self.skip_only_newlines();
                }
                let rp = self.expect(&TokenKind::RParen, "')'")?;
                self.end_of_assert()?;
                Ok(Stmt {
                    kind: StmtKind::Assert { cond, message, written: written.map(Box::new) },
                    span: start.merge(rp.span),
                })
            }
            TokenKind::Ident(s)
                if crate::builtins::global_named(s)
                    .is_some_and(|d| matches!(d.op, crate::builtins::Builtin::Panic | crate::builtins::Builtin::Unreachable))
                    && matches!(self.peek_at(1).kind, TokenKind::LParen) =>
            {
                let is_panic = s == "panic";
                self.advance(); // the name
                self.advance(); // '('
                self.skip_only_newlines();
                let msg = if is_panic { Some(self.parse_expr(true)?) } else { None };
                self.skip_only_newlines();
                if is_panic && self.eat(&TokenKind::Comma) {
                    self.skip_only_newlines();
                }
                let rp = self.expect(&TokenKind::RParen, if is_panic { "')'" } else { "')': `unreachable` takes no message" })?;
                Ok(Stmt {
                    kind: StmtKind::Panic { msg },
                    span: start.merge(rp.span),
                })
            }
            _ => {
                let expr = self.parse_expr(true)?;
                let op = match self.kind() {
                    TokenKind::Eq => Some(AssignOp::Assign),
                    TokenKind::PlusEq => Some(AssignOp::AddAssign),
                    TokenKind::MinusEq => Some(AssignOp::SubAssign),
                    TokenKind::StarEq => Some(AssignOp::MulAssign),
                    TokenKind::PlusPercentEq => Some(AssignOp::AddWrapAssign),
                    TokenKind::MinusPercentEq => Some(AssignOp::SubWrapAssign),
                    TokenKind::StarPercentEq => Some(AssignOp::MulWrapAssign),
                    TokenKind::SlashEq => Some(AssignOp::DivAssign),
                    TokenKind::PercentEq => Some(AssignOp::ModAssign),
                    TokenKind::AmpEq => Some(AssignOp::BitAndAssign),
                    TokenKind::PipeEq => Some(AssignOp::BitOrAssign),
                    TokenKind::CaretEq => Some(AssignOp::BitXorAssign),
                    TokenKind::ShlEq => Some(AssignOp::ShlAssign),
                    TokenKind::ShrEq => Some(AssignOp::ShrAssign),
                    _ => None,
                };
                if let Some(op) = op {
                    self.advance();
                    self.skip_only_newlines();
                    let val = self.parse_expr(true)?;
                    let span = expr.span.merge(val.span);
                    Ok(Stmt {
                        kind: StmtKind::Assign {
                            target: Box::new(expr),
                            op,
                            value: val,
                        },
                        span,
                    })
                } else {
                    let span = expr.span;
                    Ok(Stmt {
                        kind: StmtKind::Expr(expr),
                        span,
                    })
                }
            }
        }
    }

    fn parse_let_stmt(&mut self, mutable: bool) -> Result<Stmt, Diagnostic> {
        let start = self.advance().span;
        // A name alone, with a type or none, is the common form; anything else is a pattern.
        let plain = matches!(self.kind(), TokenKind::Ident(_)) && matches!(self.peek_at(1).kind, TokenKind::Eq | TokenKind::Colon);
        let opens = matches!(self.kind(), TokenKind::LParen | TokenKind::LBracket | TokenKind::Amp)
            || (matches!(self.kind(), TokenKind::Ident(_)) && matches!(self.peek_at(1).kind, TokenKind::LBrace | TokenKind::LParen | TokenKind::Dot | TokenKind::LBracket));
        if !plain && opens {
            let pattern = self.parse_pattern_atom()?;
            self.expect(&TokenKind::Eq, "'='")?;
            self.skip_only_newlines();
            let init = self.parse_expr(true)?;
            let span = start.merge(init.span);
            return Ok(Stmt { kind: StmtKind::LetPattern { mutable, pattern: Box::new(pattern), init }, span });
        }
        let (name, _) = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "'='")?;
        self.skip_only_newlines();
        let init = self.parse_expr(true)?;
        let span = start.merge(init.span);
        Ok(Stmt {
            kind: StmtKind::Let {
                mutable,
                name,
                ty: ty.map(Box::new),
                init,
            },
            span,
        })
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::If, "'if'")?.span;
        self.refuse_let()?;
        let cond = self.parse_expr(false)?;
        self.refuse_assign()?;
        self.skip_only_newlines();
        let then_block = self.parse_block()?;
        let mut end = then_block.span;
        let else_branch = if self.eat(&TokenKind::Else) {
            self.skip_only_newlines();
            if matches!(self.kind(), TokenKind::If) {
                let elif = self.parse_if_stmt()?;
                end = elif.span;
                Some(Box::new(ElseBranch::ElseIf(elif)))
            } else {
                let eb = self.parse_block()?;
                end = eb.span;
                Some(Box::new(ElseBranch::Block(eb)))
            }
        } else {
            None
        };
        Ok(Stmt {
            kind: StmtKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_loop_stmt(&mut self, label: Option<String>, start: Span) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Loop, "'loop'")?;
        self.refuse_let()?;
        self.skip_only_newlines();
        let kind = if matches!(self.kind(), TokenKind::LBrace) {
            LoopKind::Infinite
        } else if let Some((tried, counted)) = self.loop_names() {
            if tried {
                self.advance();
            }
            let index_var = if counted {
                let (name, _) = self.expect_ident("loop index variable")?;
                self.expect(&TokenKind::Comma, "','")?;
                Some(name)
            } else {
                None
            };
            let view = self.eat(&TokenKind::Amp);
            let (var, _) = self.expect_ident("loop variable")?;
            self.expect(&TokenKind::In, "'in'")?;
            let first = self.parse_expr(false)?;
            let through = matches!(self.kind(), TokenKind::DotDotEq);
            if index_var.is_none() && !view && !tried && (through || matches!(self.kind(), TokenKind::DotDot)) {
                self.advance();
                LoopKind::Range { var, start: first, end: self.parse_expr(false)?, through }
            } else {
                LoopKind::Each { index_var, var, view, tried, iterable: first }
            }
        } else {
            let cond = self.parse_expr(false)?;
            LoopKind::While(cond)
        };
        self.skip_only_newlines();
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(Stmt {
            kind: StmtKind::Loop { label, kind: Box::new(kind), body },
            span,
        })
    }

    /// Whether what follows `loop` names what each turn is given, `x in`, `i, x in`, `&x in`, `try x in`:
    /// whether it says `try`, and whether it counts.
    fn loop_names(&self) -> Option<(bool, bool)> {
        let name = |at: usize| matches!(self.peek_at(at).kind, TokenKind::Ident(_));
        let is = |at: usize, k: TokenKind| self.peek_at(at).kind == k;
        let tried = is(0, TokenKind::Try);
        let mut at = usize::from(tried);
        let counted = name(at) && is(at + 1, TokenKind::Comma);
        at += if counted { 2 } else { 0 };
        at += usize::from(is(at, TokenKind::Amp));
        (name(at) && is(at + 1, TokenKind::In)).then_some((tried, counted))
    }

    /// An error here, for a form that another language has.
    fn elsewhere<T>(&self, message: &str) -> Result<T, Diagnostic> {
        Err(Diagnostic::new(self.span(), &self.file_name, message))
    }

    /// `if let`, `while let`, `loop let`, with the first word read.
    fn refuse_let(&self) -> Result<(), Diagnostic> {
        match self.kind() {
            TokenKind::Let | TokenKind::Var => self.elsewhere("no pattern stands in a condition: a `match` takes a value apart, `match x { null => ...  v => ... }`, and `==` tests for a variant that carries nothing, `x == Shape.Empty`"),
            _ => Ok(()),
        }
    }

    /// An arm up to its body: the pattern, a guard, and the `=>`.
    fn parse_arm_head(&mut self) -> Result<(Pattern, Option<Expr>), Diagnostic> {
        let next = &self.peek_at(1).kind;
        match self.kind() {
            TokenKind::Else => return self.elsewhere("the arm for whatever is left is `_ => ...`"),
            TokenKind::Ident(s) if s == "default" && matches!(next, TokenKind::FatArrow | TokenKind::Colon | TokenKind::Arrow) => {
                return self.elsewhere("the arm for whatever is left is `_ => ...`");
            }
            TokenKind::Ident(s) if s == "case" && !matches!(next, TokenKind::FatArrow | TokenKind::Pipe | TokenKind::If | TokenKind::Comma | TokenKind::LParen) => {
                return self.elsewhere("an arm begins with its pattern, with no `case` before it: `1 => ...`");
            }
            _ => {}
        }
        let pattern = self.parse_pattern()?;
        let guard = if self.eat(&TokenKind::If) { Some(self.parse_expr(false)?) } else { None };
        match self.kind() {
            TokenKind::Comma => return self.elsewhere("patterns that share an arm are joined with `|`: `1 | 2 => ...`"),
            TokenKind::Arrow | TokenKind::Colon => return self.elsewhere("an arm is written `pattern => ...`"),
            _ => self.expect(&TokenKind::FatArrow, "'=>'")?,
        };
        self.skip_only_newlines();
        if matches!(self.kind(), TokenKind::Pipe) {
            return self.elsewhere("what a variant carries is named in the pattern: `Circle(r) => ...`, or `Circle(&r) => ...` for a pointer to it");
        }
        Ok((pattern, guard))
    }

    fn parse_match_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(&TokenKind::Match, "'match'")?.span;
        let scrutinee = self.parse_expr(false)?;
        self.skip_only_newlines();
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut arms = Vec::new();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            let arm_start = self.span();
            let (pattern, guard) = self.parse_arm_head()?;
            let body = if matches!(self.kind(), TokenKind::LBrace) {
                self.parse_block()?
            } else {
                let st = self.parse_stmt()?;
                let sp = st.span;
                Block {
                    stmts: vec![st],
                    span: sp,
                }
            };
            let arm_span = arm_start.merge(body.span);
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: arm_span,
            });
            self.eat(&TokenKind::Comma);
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        arms.shrink_to_fit();
        Ok(Stmt {
            kind: StmtKind::Match { scrutinee, arms },
            span: start.merge(end),
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let first = self.parse_pattern_atom()?;
        if !matches!(self.kind(), TokenKind::Pipe) {
            return Ok(first);
        }
        let mut pats = vec![first];
        while self.eat(&TokenKind::Pipe) {
            self.skip_only_newlines();
            pats.push(self.parse_pattern_atom()?);
        }
        Ok(Pattern::Or(pats))
    }

    /// A number or a character in a pattern, and where it is written.
    fn parse_pattern_int(&mut self) -> Result<(i128, Span), Diagnostic> {
        let from = self.span();
        let value = self.parse_pattern_int_value()?;
        let end = self.tokens[self.pos.saturating_sub(1)].span.end();
        Ok((value, from.until(end)))
    }

    fn parse_pattern_int_value(&mut self) -> Result<i128, Diagnostic> {
        match self.kind().clone() {
            TokenKind::Int(n) => {
                self.advance();
                Ok(n as i128)
            }
            TokenKind::UInt(n) => {
                self.advance();
                Ok(n as i128)
            }
            TokenKind::Char(c) => {
                self.advance();
                Ok(c as i128)
            }
            TokenKind::Minus => {
                self.advance();
                match self.advance().kind {
                    TokenKind::Int(n) => Ok(-(n as i128)),
                    TokenKind::UInt(n) => Ok(-(n as i128)),
                    other => Err(Diagnostic::new(
                        self.span(),
                        &self.file_name,
                        format!("expected integer after '-' in pattern, found {}", other.spelled()),
                    )),
                }
            }
            other => Err(Diagnostic::new(
                self.span(),
                &self.file_name,
                format!("expected integer or char in range pattern, found {}", other.spelled()),
            )),
        }
    }

    fn parse_pattern_atom(&mut self) -> Result<Pattern, Diagnostic> {
        self.guard_depth()?;
        match self.kind().clone() {
            TokenKind::Ident(s) if s == "_" => {
                self.advance();
                Ok(Pattern::Wildcard)
            }
            TokenKind::Int(_) | TokenKind::UInt(_) | TokenKind::Char(_) | TokenKind::Minus => {
                let (start, start_span) = self.parse_pattern_int()?;
                if self.eat(&TokenKind::DotDotEq) {
                    let (end, end_span) = self.parse_pattern_int()?;
                    Ok(Pattern::Range { start, end, start_span, end_span })
                } else if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotDot) {
                    Err(Diagnostic::new(self.span(), &self.file_name, "a span in a pattern is written `1..=5`, both ends included"))
                } else {
                    Ok(Pattern::Int(start, start_span))
                }
            }
            TokenKind::True => {
                self.advance();
                Ok(Pattern::Bool(true))
            }
            TokenKind::Null => {
                self.advance();
                Ok(Pattern::Null)
            }
            TokenKind::False => {
                self.advance();
                Ok(Pattern::Bool(false))
            }
            TokenKind::Str(text) => {
                let text_span = self.advance().span;
                Ok(match self.parse_rest()? {
                    Some(rest) => Pattern::TextAnd { text, text_span, ends: false, rest },
                    None => Pattern::Text(text, text_span),
                })
            }
            TokenKind::DotDot | TokenKind::Caret => {
                let rest = self.parse_rest()?.expect("a rest begins with its mark");
                let TokenKind::Str(text) = self.kind().clone() else {
                    return Err(Diagnostic::new(
                        self.span(),
                        &self.file_name,
                        "`..` outside brackets stands beside a text: `\"GET \" ..path`, `..stem \".str\"`; a span of numbers is written `1..=5`",
                    ));
                };
                let text_span = self.advance().span;
                if matches!(rest.kind, RestKind::Row(_)) {
                    return Err(Diagnostic::new(rest.span, &self.file_name, "`^name` stands after a text, for a row has no end to count back from: what comes before one is `..name`"));
                }
                if matches!(self.kind(), TokenKind::DotDot | TokenKind::Caret) {
                    return Err(Diagnostic::new(self.span(), &self.file_name, "one rest to a pattern, before a text or after it: to look for a text inside another, use a guard"));
                }
                Ok(Pattern::TextAnd { text, text_span, ends: true, rest })
            }
            TokenKind::Float(_) => Err(Diagnostic::new(
                self.span(),
                &self.file_name,
                "a float is no pattern: being equal to one is seldom what is meant. Compare in a guard, `x if x < 0.5 => ...`",
            )),
            TokenKind::Quoted(name) => {
                let span = self.advance().span;
                self.no_discard(&name, span, "give the value a name to compare with it")?;
                Ok(Pattern::Equal(name, span))
            }
            TokenKind::Amp if !matches!((&self.peek_at(1).kind, &self.peek_at(2).kind), (TokenKind::Ident(m), TokenKind::Ident(_)) if m == "mut") => {
                let start = self.advance().span;
                let (name, at) = self.expect_ident("name for the part")?;
                Ok(Pattern::View(name, start.merge(at)))
            }
            TokenKind::Ok | TokenKind::Err => {
                let whole = matches!(self.kind(), TokenKind::Ok);
                let start = self.advance().span;
                self.expect(&TokenKind::LParen, "'('")?;
                let inner = if whole && matches!(self.kind(), TokenKind::RParen) { None } else { Some(Box::new(self.parse_pattern()?)) };
                let span = start.merge(self.expect(&TokenKind::RParen, "')'")?.span);
                Ok(match inner {
                    Some(inner) if !whole => Pattern::Err(inner, span),
                    inner => Pattern::Ok(inner, span),
                })
            }
            TokenKind::LParen => {
                let start = self.advance().span;
                let mut parts = Vec::new();
                self.skip_only_newlines();
                loop {
                    parts.push(self.parse_pattern()?);
                    self.skip_only_newlines();
                    let more = self.eat(&TokenKind::Comma);
                    self.skip_only_newlines();
                    if matches!(self.kind(), TokenKind::RParen) {
                        // `(p)` is `p`, as `(v)` is `v`.
                        let span = start.merge(self.advance().span);
                        return Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Pattern::Tuple(parts, span) });
                    }
                    if !more {
                        self.expect(&TokenKind::RParen, "',' or ')'")?;
                    }
                }
            }
            TokenKind::LBracket => self.parse_list_pattern(),
            TokenKind::Amp | TokenKind::Star => self.elsewhere("`&name` is a pointer to the part, to write it through: `Circle(&r) => r.* = 0`"),
            TokenKind::Ident(s) if matches!(s.as_str(), "ref" | "mut") && matches!(self.peek_at(1).kind, TokenKind::Ident(_)) => {
                self.elsewhere("a name in a pattern stands alone, and `&name` is a pointer to the part, to write it through: `Circle(&r) => r.* = 0`")
            }
            TokenKind::Let | TokenKind::Var => self.elsewhere("a name in a pattern binds as it stands, with no `let` or `var`: `Circle(r) => ...`"),
            TokenKind::Ident(_) if self.record_pattern_ahead() => self.parse_record_pattern(),
            TokenKind::Ident(first) => {
                let mut span = self.advance().span;
                let mut path = vec![first];
                while self.eat(&TokenKind::Dot) {
                    let (seg, at) = self.expect_ident("variant name")?;
                    span = span.merge(at);
                    path.push(seg);
                }
                let mut args = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    self.skip_only_newlines();
                    while !matches!(self.kind(), TokenKind::RParen | TokenKind::Eof) {
                        args.push(self.parse_pattern()?);
                        self.skip_only_newlines();
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                        self.skip_only_newlines();
                    }
                    span = span.merge(self.expect(&TokenKind::RParen, "')'")?.span);
                }
                Ok(Pattern::Named { path, args, span })
            }
            other => Err(Diagnostic::new(
                self.span(),
                &self.file_name,
                format!("expected match pattern, found {}", other.spelled()),
            )),
        }
    }

    /// `..`, `..name` or `^name`, if one is next. A name on the next line is an arm's own.
    fn parse_rest(&mut self) -> Result<Option<Rest>, Diagnostic> {
        let span = self.span();
        if self.eat(&TokenKind::Caret) {
            let (name, at) = self.expect_ident("name for the row")?;
            return Ok(Some(Rest { kind: RestKind::Row(name), span: span.merge(at) }));
        }
        if !self.eat(&TokenKind::DotDot) {
            return Ok(None);
        }
        Ok(Some(match self.kind().clone() {
            TokenKind::Ident(name) if name != "_" => Rest { kind: RestKind::Slice(name), span: span.merge(self.advance().span) },
            TokenKind::Ident(_) => Rest { kind: RestKind::Skipped, span: span.merge(self.advance().span) },
            _ => Rest { kind: RestKind::Skipped, span },
        }))
    }

    /// `[a, b]`, with one rest at most, wherever it stands; a row's rest has no end to count
    /// back from, so nothing follows it.
    fn parse_list_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let start = self.expect(&TokenKind::LBracket, "'['")?.span;
        let (mut front, mut back, mut rest) = (Vec::new(), Vec::new(), None::<Rest>);
        self.skip_only_newlines();
        while !matches!(self.kind(), TokenKind::RBracket | TokenKind::Eof) {
            let at = self.span();
            if matches!(self.kind(), TokenKind::DotDot) && matches!(self.peek_at(1).kind, TokenKind::Str(_))
                || matches!(self.kind(), TokenKind::DotDot) && matches!(self.peek_at(2).kind, TokenKind::Str(_)) && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
            {
                // `..stem ".str"` is an item: a text by its end.
                let item = self.parse_pattern()?;
                if rest.is_some() { back.push(item) } else { front.push(item) }
            } else if let Some(r) = self.parse_rest()? {
                if rest.is_some() {
                    return Err(Diagnostic::new(at, &self.file_name, "one rest to a pattern: where a second would begin is not known"));
                }
                rest = Some(r);
            } else {
                let item = self.parse_pattern()?;
                if let Some(Rest { kind: RestKind::Row(name), .. }) = &rest {
                    return Err(Diagnostic::new(
                        at,
                        &self.file_name,
                        format!("nothing follows `^{name}`: a row has no end to count back from. `..{name}` is a slice, which has"),
                    ));
                }
                if rest.is_some() { back.push(item) } else { front.push(item) }
            }
            self.skip_only_newlines();
            if !self.eat(&TokenKind::Comma) {
                break;
            }
            self.skip_only_newlines();
        }
        let span = start.merge(self.expect(&TokenKind::RBracket, "',' or ']'")?.span);
        Ok(Pattern::List { front, rest, back, span })
    }

    /// Whether what is next is a type and a `{`: a record's pattern.
    fn record_pattern_ahead(&mut self) -> bool {
        let mut i = 1;
        while matches!(self.peek_at(i).kind, TokenKind::Dot) && matches!(self.peek_at(i + 1).kind, TokenKind::Ident(_)) {
            i += 2;
        }
        if matches!(self.peek_at(i).kind, TokenKind::LBracket) {
            let mut depth = 0;
            loop {
                match self.peek_at(i).kind {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => depth -= 1,
                    TokenKind::Eof | TokenKind::FatArrow | TokenKind::Newline => return false,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
        }
        matches!(self.peek_at(i).kind, TokenKind::LBrace)
    }

    fn parse_record_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let ty = self.parse_type_atom()?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        let (mut fields, mut open) = (Vec::new(), false);
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.kind(), TokenKind::DotDot) {
                self.advance();
                open = true;
                self.eat(&TokenKind::Comma);
                self.skip_newlines();
                if !matches!(self.kind(), TokenKind::RBrace) {
                    return Err(Diagnostic::new(self.span(), &self.file_name, "`..` stands last in a record's pattern, for the fields not named"));
                }
                break;
            }
            // `&w` alone is a view of the field `w`.
            if matches!(self.kind(), TokenKind::Amp) {
                let start = self.advance().span;
                let (name, at) = self.expect_ident("field name")?;
                let span = start.merge(at);
                fields.push(FieldPattern { pattern: Pattern::View(name.clone(), span), name, short: true, span });
            } else {
                let (name, span) = self.expect_ident("field name")?;
                let short = !self.eat(&TokenKind::Colon);
                let pattern = if short {
                    Pattern::Named { path: vec![name.clone()], args: Vec::new(), span }
                } else {
                    self.skip_only_newlines();
                    self.parse_pattern()?
                };
                fields.push(FieldPattern { name, pattern, short, span });
            }
            self.eat(&TokenKind::Comma);
            self.skip_newlines();
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(Pattern::Record { ty, fields, open })
    }

    pub fn parse_expr(&mut self, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        self.parse_catch(allow_struct_lit)
    }

    fn parse_catch(&mut self, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_binary(1, allow_struct_lit)?;
        let mut links = 0;
        while self.eat(&TokenKind::Catch) {
            self.guard_chain(&mut links)?;
            let err_binding = if self.eat(&TokenKind::Pipe) {
                let (name, _) = self.expect_ident("error binding name")?;
                self.expect(&TokenKind::Pipe, "'|'")?;
                Some(name)
            } else {
                None
            };
            self.skip_only_newlines();
            let handler = if matches!(self.kind(), TokenKind::LBrace) {
                self.parse_block()?
            } else if self.at_leaving() {
                self.parse_leaving(allow_struct_lit)?
            } else {
                let fallback = self.parse_expr(allow_struct_lit)?;
                let sp = fallback.span;
                Block {
                    stmts: vec![Stmt {
                        kind: StmtKind::Expr(fallback),
                        span: sp,
                    }],
                    span: sp,
                }
            };
            let span = expr.span.merge(handler.span);
            expr = Expr {
                kind: ExprKind::Catch {
                    expr: Box::new(expr),
                    err_binding,
                    handler: Box::new(handler),
                },
                span,
            };
        }
        Ok(expr)
    }

    fn binop_prec(kind: &TokenKind) -> Option<(u8, BinaryOp)> {
        match kind {
            TokenKind::PipePipe => Some((1, BinaryOp::Or)),
            TokenKind::AmpAmp => Some((2, BinaryOp::And)),
            TokenKind::Pipe => Some((3, BinaryOp::BitOr)),
            TokenKind::Caret => Some((4, BinaryOp::BitXor)),
            TokenKind::Amp => Some((5, BinaryOp::BitAnd)),
            TokenKind::EqEq => Some((6, BinaryOp::Eq)),
            TokenKind::BangEq => Some((6, BinaryOp::Ne)),
            TokenKind::Lt => Some((7, BinaryOp::Lt)),
            TokenKind::LtEq => Some((7, BinaryOp::Le)),
            TokenKind::Gt => Some((7, BinaryOp::Gt)),
            TokenKind::GtEq => Some((7, BinaryOp::Ge)),
            TokenKind::Shl => Some((8, BinaryOp::Shl)),
            TokenKind::Shr => Some((8, BinaryOp::Shr)),
            TokenKind::Plus | TokenKind::PlusPercent => Some((9, BinaryOp::Add)),
            TokenKind::Minus | TokenKind::MinusPercent => Some((9, BinaryOp::Sub)),
            TokenKind::Star | TokenKind::StarPercent => Some((10, BinaryOp::Mul)),
            TokenKind::Slash => Some((10, BinaryOp::Div)),
            TokenKind::Percent => Some((10, BinaryOp::Mod)),
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_cast(allow_struct_lit)?;
        if matches!((self.kind(), &self.peek_at(1).kind), (TokenKind::Ident(s), TokenKind::Ident(_) | TokenKind::Null) if s == "is") {
            return self.elsewhere("there is no `is`: `==` tests for a variant that carries nothing, `x == Shape.Empty`, and for `null`; a `match` takes apart one that carries something");
        }
        let mut links = 0;
        while let Some((prec, op)) = Self::binop_prec(self.kind()) {
            if prec < min_prec {
                break;
            }
            self.guard_chain(&mut links)?;
            let wrapping = matches!(
                self.kind(),
                TokenKind::PlusPercent | TokenKind::MinusPercent | TokenKind::StarPercent
            );
            self.advance();
            self.skip_only_newlines();
            let right = self.parse_binary(prec + 1, allow_struct_lit)?;
            let span = left.span.merge(right.span);
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    wrapping,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_cast(&mut self, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_unary(allow_struct_lit)?;
        let mut links = 0;
        while self.eat(&TokenKind::As) {
            self.guard_chain(&mut links)?;
            let ty = self.parse_type()?;
            let span = expr.span.merge(ty.span);
            expr = Expr {
                kind: ExprKind::Cast {
                    expr: Box::new(expr),
                    ty: Box::new(ty),
                },
                span,
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        self.guard_depth()?;
        let start = self.span();
        match self.kind() {
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Tilde => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::BitNot,
                        expr: Box::new(expr),
                    },
                    span,
                })
            }
            TokenKind::Amp => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::AddrOf(Box::new(expr)),
                    span,
                })
            }
            TokenKind::Caret => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr { kind: ExprKind::RowAt(Box::new(expr)), span })
            }
            TokenKind::Try => {
                self.advance();
                let expr = self.parse_unary(allow_struct_lit)?;
                let span = start.merge(expr.span);
                Ok(Expr {
                    kind: ExprKind::Try(Box::new(expr)),
                    span,
                })
            }
            _ => self.parse_postfix(allow_struct_lit),
        }
    }

    /// `[A, B]` read as types if it can be, and where it ends; if not, nothing is read.
    fn types_in_brackets(&mut self) -> Option<(Vec<TypeExpr>, Span)> {
        if !matches!(self.kind(), TokenKind::LBracket) || self.no_types.contains(&self.pos) {
            return None;
        }
        let saved = self.pos;
        self.advance(); // '['
        let mut args = Vec::new();
        self.skip_only_newlines();
        while let Ok(t) = self.parse_type() {
            args.push(t);
            self.skip_only_newlines();
            let more = self.eat(&TokenKind::Comma);
            self.skip_only_newlines();
            if matches!(self.kind(), TokenKind::RBracket) {
                return Some((args, self.advance().span));
            }
            if !more {
                break;
            }
        }
        self.pos = saved;
        self.no_types.insert(saved);
        None
    }

    /// Whether `[A, B]` or `[*u8]` after a name, with no `(` or `{` after it, gives a generic function as a value
    /// (M323). Only where no index could be meant: more than one, or one that is only a type (a pointer, optional,
    /// slice, array, function or error union type); a single name or value is left to be read as an index, and so is a
    /// tuple of these, which is written as a tuple of values is.
    fn only_types(args: &[TypeExpr]) -> bool {
        fn only_a_type(t: &TypeExpr) -> bool {
            match &t.kind {
                TypeExprKind::Named { args: parts, .. } | TypeExprKind::Tuple(parts) => parts.iter().any(only_a_type),
                TypeExprKind::Value(_) => false,
                _ => true,
            }
        }
        args.len() >= 2 || args.iter().any(only_a_type)
    }

    fn parse_postfix(&mut self, allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        // `$` marks one call, or what is in the parentheses after it.
        let mut mark = matches!(self.kind(), TokenKind::Dollar).then(|| self.advance().span);
        let in_parens = matches!(self.kind(), TokenKind::LParen);
        let mut expr = self.parse_primary(allow_struct_lit)?;
        let mut marked = None;
        let mut links = 0;
        loop {
            if (in_parens || matches!(expr.kind, ExprKind::Call { .. }))
                && let Some(at) = mark.take()
            {
                let span = at.merge(expr.span);
                expr = Expr { kind: ExprKind::Fixed(Box::new(expr)), span };
                marked = (!in_parens).then_some(at);
            }
            // A method called on what is marked runs with the program, which `$` before it all hides.
            if let Some(at) = marked
                && matches!(self.kind(), TokenKind::LParen | TokenKind::LBracket)
                && let ExprKind::Field { base, name } = &expr.kind
                && matches!(base.kind, ExprKind::Fixed(_))
                && (matches!(self.kind(), TokenKind::LParen) || self.starts_generic_call())
            {
                return Err(Diagnostic::new(at, &self.file_name, format!("`$` marks the first call alone, so `{name}` would run with the program: write `$(...)` around all that is worked out when compiling, or `($...).{name}(...)`")));
            }
            self.guard_chain(&mut links)?;
            match self.kind() {
                TokenKind::DotStar => {
                    let sp = self.advance().span;
                    let span = expr.span.merge(sp);
                    expr = Expr {
                        kind: ExprKind::Deref(Box::new(expr)),
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.advance();
                    let (name, nspan) = match self.kind().clone() {
                        TokenKind::Int(idx) => {
                            let sp = self.advance().span;
                            (idx.to_string(), sp)
                        }
                        TokenKind::Newline if matches!(expr.kind, ExprKind::Int(_)) => {
                            return Err(Diagnostic::new(self.span(), &self.file_name, "a number with a point has a digit after it, as in `5.0`".to_string()));
                        }
                        _ => self.expect_ident("field or method name")?,
                    };
                    let span = expr.span.merge(nspan);
                    expr = Expr {
                        kind: ExprKind::Field {
                            base: Box::new(expr),
                            name,
                        },
                        span,
                    };
                }
                TokenKind::LParen => {
                    let (args, end) = self.parse_call_args()?;
                    let span = expr.span.merge(end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            type_args: Vec::new(),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    // A generic call `foo[T](...)`, a generic record `Vec[T] { ... }` or `foo[*u8]`, read once: what
                    // stands in a bracket may have as much in it again.
                    let saved = self.pos;
                    if let Some((type_args, end)) = self.types_in_brackets() {
                        if matches!(self.kind(), TokenKind::LParen) {
                            let (args, end) = self.parse_call_args()?;
                            let span = expr.span.merge(end);
                            expr = Expr { kind: ExprKind::Call { callee: Box::new(expr), type_args, args }, span };
                            continue;
                        }
                        if allow_struct_lit
                            && matches!(self.kind(), TokenKind::LBrace)
                            && let Some((module, name)) = Self::expr_as_type_path(&expr)
                        {
                            let (fields, end) = self.parse_struct_lit_fields()?;
                            let span = expr.span.merge(end);
                            let ty = Box::new(TypeExpr { kind: TypeExprKind::Named { module, name, args: type_args }, span });
                            expr = Expr { kind: ExprKind::StructLit { ty, fields }, span };
                            continue;
                        }
                        if Self::only_types(&type_args) {
                            let span = expr.span.merge(end);
                            expr = Expr { kind: ExprKind::Instantiate { base: Box::new(expr), type_args }, span };
                            continue;
                        }
                        self.pos = saved;
                    }
                    // Regular indexing `a[i]` or slicing `a[i..j]`
                    self.advance(); // '['
                    self.skip_only_newlines();
                    if self.eat(&TokenKind::DotDot) {
                        self.skip_only_newlines();
                        let end_e = if matches!(self.kind(), TokenKind::RBracket) {
                            None
                        } else {
                            Some(Box::new(self.parse_expr(true)?))
                        };
                        self.skip_only_newlines();
                        let rb = self.expect(&TokenKind::RBracket, "']'")?;
                        let span = expr.span.merge(rb.span);
                        expr = Expr {
                            kind: ExprKind::SliceExpr {
                                base: Box::new(expr),
                                start: None,
                                end: end_e,
                            },
                            span,
                        };
                    } else {
                        let first = self.parse_expr(true)?;
                        self.skip_only_newlines();
                        if self.eat(&TokenKind::DotDot) {
                            self.skip_only_newlines();
                            let end_e = if matches!(self.kind(), TokenKind::RBracket) {
                                None
                            } else {
                                Some(Box::new(self.parse_expr(true)?))
                            };
                            self.skip_only_newlines();
                            let rb = self.expect(&TokenKind::RBracket, "']'")?;
                            let span = expr.span.merge(rb.span);
                            expr = Expr {
                                kind: ExprKind::SliceExpr {
                                    base: Box::new(expr),
                                    start: Some(Box::new(first)),
                                    end: end_e,
                                },
                                span,
                            };
                        } else {
                            self.skip_only_newlines();
                            let rb = self.expect(&TokenKind::RBracket, "']'")?;
                            let span = expr.span.merge(rb.span);
                            expr = Expr {
                                kind: ExprKind::Index {
                                    base: Box::new(expr),
                                    index: Box::new(first),
                                },
                                span,
                            };
                        }
                    }
                }
                TokenKind::LBrace if allow_struct_lit => {
                    if let Some((module, name)) = Self::expr_as_type_path(&expr) {
                        let (fields, end) = self.parse_struct_lit_fields()?;
                        let span = expr.span.merge(end);
                        expr = Expr {
                            kind: ExprKind::StructLit {
                                ty: Box::new(TypeExpr { kind: TypeExprKind::Named { module, name, args: Vec::new() }, span }),
                                fields,
                            },
                            span,
                        };
                    } else {
                        break;
                    }
                }
                // No arm and no statement starts with a word and a `:`, so this is a record.
                TokenKind::LBrace if matches!((&self.peek_at(1).kind, &self.peek_at(2).kind), (TokenKind::Ident(_), TokenKind::Colon)) => {
                    let named = if let ExprKind::Index { base, .. } = &expr.kind { base } else { &expr };
                    match Self::expr_as_type_path(named) {
                        Some((_, name)) if name.starts_with(|c: char| c.is_uppercase()) => {
                            let message = format!("a record here goes in brackets, `({name} {{ ... }})`: the `{{` after `match`, `if` or `loop` starts its block");
                            return Err(Diagnostic::new(self.span(), &self.file_name, message));
                        }
                        _ => break,
                    }
                }
                _ => break,
            }
        }
        if let Some(at) = mark {
            return Err(Diagnostic::new(at, &self.file_name, "`$` marks a call or an expression in parentheses to be worked out when compiling: `$make()`, `$(a + b)`"));
        }
        Ok(expr)
    }

    /// Whether what is ahead is type arguments and a call's `(`.
    fn starts_generic_call(&mut self) -> bool {
        let saved = self.pos;
        let found = self.types_in_brackets().is_some() && matches!(self.kind(), TokenKind::LParen);
        self.pos = saved;
        found
    }

    fn expr_as_type_path(expr: &Expr) -> Option<(Option<String>, String)> {
        match &expr.kind {
            ExprKind::Ident(name) => Some((None, name.clone())),
            ExprKind::Field { base, name } => {
                if let ExprKind::Ident(m) = &base.kind {
                    Some((Some(m.clone()), name.clone()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn parse_call_args(&mut self) -> Result<(Vec<Expr>, Span), Diagnostic> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut args = Vec::new();
        self.skip_only_newlines();
        if !matches!(self.kind(), TokenKind::RParen) {
            loop {
                self.skip_only_newlines();
                args.push(self.parse_expr(true)?);
                if matches!(self.kind(), TokenKind::Colon) {
                    return Err(Diagnostic::new(self.span(), &self.file_name, "arguments are given in order, with no names; a record's fields have names".to_string()));
                }
                self.skip_only_newlines();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_only_newlines();
                if matches!(self.kind(), TokenKind::RParen) {
                    break;
                }
            }
        }
        let rp = self.expect(&TokenKind::RParen, "')'")?;
        args.shrink_to_fit();
        Ok((args, rp.span))
    }

    fn parse_struct_lit_fields(&mut self) -> Result<(Vec<(String, Expr)>, Span), Diagnostic> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        let mut fields = Vec::new();
        self.skip_newlines();
        while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
            let (fname, at) = self.expect_ident("field name")?;
            // `P { x, y }`: a field by its name alone is given what that name has.
            let val = if matches!(self.kind(), TokenKind::Comma | TokenKind::RBrace | TokenKind::Newline) {
                self.no_discard(&fname, at, "give the value a name to read it")?;
                Expr { kind: ExprKind::Ident(fname.clone()), span: at }
            } else {
                self.expect(&TokenKind::Colon, "':'")?;
                self.skip_only_newlines();
                self.parse_expr(true)?
            };
            fields.push((fname, val));
            self.eat(&TokenKind::Comma);
            self.skip_newlines();
        }
        let rb = self.expect(&TokenKind::RBrace, "'}'")?;
        fields.shrink_to_fit();
        Ok((fields, rb.span))
    }

    /// The parenthesised part of a call to built-in `def`, whose name has been read and
    /// whose `(` is next, in the form its table entry gives. How many values it takes is
    /// checked by the type checker.
    fn parse_builtin_args(&mut self, def: &crate::builtins::Def, start: Span) -> Result<Expr, Diagnostic> {
        use crate::builtins::Args;
        self.expect(&TokenKind::LParen, "'('")?;
        let (mut ty, mut field, mut args) = (None, None, Vec::new());
        // Line ends may come inside the parentheses, and a comma after the last, as in any call.
        self.skip_only_newlines();
        match def.args {
            Args::Type => ty = Some(self.parse_type()?),
            Args::TypeAndField => {
                ty = Some(self.parse_type()?);
                self.skip_only_newlines();
                self.expect(&TokenKind::Comma, "','")?;
                self.skip_only_newlines();
                field = Some(self.expect_ident("field name")?.0);
            }
            Args::Values(_) | Args::Declared => {
                while !matches!(self.kind(), TokenKind::RParen) {
                    args.push(self.parse_expr(true)?);
                    self.skip_only_newlines();
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    self.skip_only_newlines();
                }
            }
        }
        self.skip_only_newlines();
        let rp = self.expect(&TokenKind::RParen, "')'")?;
        if def.op == crate::builtins::Builtin::Embed {
            let [Expr { kind: ExprKind::Str(path), span }] = &args[..] else {
                return Err(Diagnostic::new(
                    start.merge(rp.span),
                    &self.file_name,
                    "`embed` takes the path of a file, written out: `embed(\"theme.css\")`",
                ));
            };
            self.embeds.push((path.clone(), *span));
        }
        Ok(Expr {
            kind: ExprKind::Builtin { op: def.op, ty: ty.map(Box::new), field, args },
            span: start.merge(rp.span),
        })
    }

    fn parse_primary(&mut self, _allow_struct_lit: bool) -> Result<Expr, Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Int(v),
                    span: tok.span,
                })
            }
            TokenKind::UInt(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::UInt(v),
                    span: tok.span,
                })
            }
            TokenKind::Float(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Float(v),
                    span: tok.span,
                })
            }
            TokenKind::Str(s) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Str(s),
                    span: tok.span,
                })
            }
            TokenKind::Char(c) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Char(c),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(true),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Bool(false),
                    span: tok.span,
                })
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Null,
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                // Only a name followed by `(` can be a built-in, so only those look in the table.
                if matches!(self.kind(), TokenKind::LParen)
                    && let Some(instead) = crate::builtins::retired(&name)
                {
                    return Err(Diagnostic::new(
                        tok.span,
                        &self.file_name,
                        format!("`{name}` is gone: {instead}"),
                    ));
                }
                if matches!(self.kind(), TokenKind::LParen)
                    && let Some(def) = crate::builtins::global_named(&name)
                    && def.op != crate::builtins::Builtin::Assert
                {
                    return self.parse_builtin_args(def, tok.span);
                }
                // `_ = value` alone.
                if !matches!(self.kind(), TokenKind::Eq) {
                    self.no_discard(&name, tok.span, "give the value a name to read it")?;
                }
                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                })
            }
            TokenKind::Match => {
                self.advance();
                let scrutinee = self.parse_expr(false)?;
                self.skip_only_newlines();
                self.expect(&TokenKind::LBrace, "'{'")?;
                let mut arms = Vec::new();
                self.skip_newlines();
                while !matches!(self.kind(), TokenKind::RBrace | TokenKind::Eof) {
                    let arm_start = self.span();
                    let (pattern, guard) = self.parse_arm_head()?;
                    let value = if matches!(self.kind(), TokenKind::LBrace) {
                        let body = self.parse_block()?;
                        self.block_value(body, "a 'match' arm")?
                    } else if self.at_leaving() {
                        let body = self.parse_leaving(true)?;
                        self.block_value(body, "a 'match' arm")?
                    } else {
                        self.parse_expr(true)?
                    };
                    let arm_span = arm_start.merge(value.span);
                    arms.push(MatchExprArm {
                        pattern,
                        guard,
                        value,
                        span: arm_span,
                    });
                    self.eat(&TokenKind::Comma);
                    self.skip_newlines();
                }
                let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
                arms.shrink_to_fit();
                Ok(Expr {
                    kind: ExprKind::MatchExpr {
                        scrutinee: Box::new(scrutinee),
                        arms,
                    },
                    span: tok.span.merge(end),
                })
            }
            TokenKind::Fn => {
                self.advance();
                if let TokenKind::Ident(name) = self.kind() {
                    return self.elsewhere(&format!("a function in another has no name of its own: write `let {name} = fn(...) {{ ... }}`"));
                }
                let params = self.parse_param_list()?;
                let ret = if self.eat(&TokenKind::Arrow) {
                    Some(self.parse_type()?)
                } else {
                    None
                };
                self.skip_only_newlines();
                let body = self.parse_body()?;
                let end = body.span;
                Ok(Expr {
                    kind: ExprKind::FnLit { params, ret: ret.map(Box::new), body: Box::new(body) },
                    span: tok.span.merge(end),
                })
            }
            TokenKind::If => {
                self.advance();
                self.refuse_let()?;
                let cond = self.parse_expr(false)?;
                self.refuse_assign()?;
                self.skip_only_newlines();
                let then_block = self.parse_block()?;
                let then_expr = self.block_value(then_block, "an 'if' expression branch")?;
                self.skip_only_newlines();
                self.expect(&TokenKind::Else, "'else'")?;
                self.skip_only_newlines();
                let (else_expr, end_span) = if matches!(self.kind(), TokenKind::If) {
                    let e = self.parse_primary(true)?;
                    let sp = e.span;
                    (e, sp)
                } else {
                    let else_block = self.parse_block()?;
                    let sp = else_block.span;
                    (self.block_value(else_block, "an 'if' expression branch")?, sp)
                };
                Ok(Expr {
                    kind: ExprKind::IfExpr {
                        cond: Box::new(cond),
                        then_expr: Box::new(then_expr),
                        else_expr: Box::new(else_expr),
                    },
                    span: tok.span.merge(end_span),
                })
            }
            TokenKind::Ok => {
                self.advance();
                self.expect(&TokenKind::LParen, "'('")?;
                self.skip_only_newlines();
                let inner = if matches!(self.kind(), TokenKind::RParen) {
                    None
                } else {
                    Some(Box::new(self.parse_expr(true)?))
                };
                self.skip_only_newlines();
                let rp = self.expect(&TokenKind::RParen, "')'")?;
                Ok(Expr {
                    kind: ExprKind::Ok(inner),
                    span: tok.span.merge(rp.span),
                })
            }
            TokenKind::Err => {
                self.advance();
                self.expect(&TokenKind::LParen, "'('")?;
                self.skip_only_newlines();
                let inner = self.parse_expr(true)?;
                self.skip_only_newlines();
                let rp = self.expect(&TokenKind::RParen, "')'")?;
                Ok(Expr {
                    kind: ExprKind::Err(Box::new(inner)),
                    span: tok.span.merge(rp.span),
                })
            }
            TokenKind::LParen => {
                self.advance();
                self.skip_only_newlines();
                let first = self.parse_expr(true)?;
                self.skip_only_newlines();
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    self.skip_only_newlines();
                    if !matches!(self.kind(), TokenKind::RParen) {
                        loop {
                            self.skip_only_newlines();
                            elems.push(self.parse_expr(true)?);
                            self.skip_only_newlines();
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            self.skip_only_newlines();
                            if matches!(self.kind(), TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    let rp = self.expect(&TokenKind::RParen, "')'")?;
                    Ok(Expr {
                        kind: ExprKind::TupleLit(elems),
                        span: tok.span.merge(rp.span),
                    })
                } else {
                    self.expect(&TokenKind::RParen, "')'")?;
                    self.parens.push((first.span.start(), first.span.end()));
                    Ok(first)
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elems = Vec::new();
                self.skip_only_newlines();
                if !matches!(self.kind(), TokenKind::RBracket) {
                    let first = self.parse_expr(true)?;
                    self.skip_only_newlines();
                    if self.eat(&TokenKind::Semi) {
                        self.skip_only_newlines();
                        let count = self.parse_expr(true)?;
                        self.skip_only_newlines();
                        let rb = self.expect(&TokenKind::RBracket, "']'")?;
                        return Ok(Expr {
                            kind: ExprKind::ArrayRepeat {
                                val: Box::new(first),
                                count: Box::new(count),
                            },
                            span: tok.span.merge(rb.span),
                        });
                    }
                    elems.push(first);
                    if self.eat(&TokenKind::Comma) {
                        self.skip_only_newlines();
                        while !matches!(self.kind(), TokenKind::RBracket) {
                            elems.push(self.parse_expr(true)?);
                            self.skip_only_newlines();
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            self.skip_only_newlines();
                        }
                    }
                }
                let rb = self.expect(&TokenKind::RBracket, "']'")?;
                elems.shrink_to_fit();
                Ok(Expr {
                    kind: ExprKind::ArrayLit(elems),
                    span: tok.span.merge(rb.span),
                })
            }
            other => Err(Diagnostic::new(
                tok.span,
                &self.file_name,
                match other {
                    TokenKind::Dot if matches!(self.peek_at(1).kind, TokenKind::Int(_)) => {
                        "a number with a point has a digit before it, as in `0.5`".to_string()
                    }
                    TokenKind::Else if self.pos > 0 && self.tokens[self.pos - 1].kind == TokenKind::RBrace => "this `else` has no `if`".to_string(),
                    TokenKind::Else => "`else` is written on the line of the `}` before it, as in `} else {`".to_string(),
                    _ => format!("expected expression, found {}", other.spelled()),
                },
            )),
        }
    }
}

/// What ends the error at the last of `tokens` where a brace is missing or one too many before it: which one, going by
/// how the lines are indented. Nothing where the braces are not to blame.
fn uneven_braces(tokens: &[Token]) -> String {
    // The brackets that are open: the line of each, how far in the line begins that it belongs to, and how far in the
    // first line in it does.
    let mut open: Vec<(&TokenKind, usize, usize, Option<usize>)> = Vec::new();
    // The first brace of this item that its line's start speaks against.
    let mut odd = None;
    let (mut line, mut indent, mut dedented, mut deeper) = (0, 0, false, false);
    for t in tokens {
        if matches!(t.kind, TokenKind::Newline) {
            continue;
        }
        let starts = t.span.line() != line;
        if starts {
            (line, indent) = (t.span.line(), t.span.col());
            (dedented, deeper) = (false, false);
            if t.kind != TokenKind::RBrace && let Some(brace) = open.iter_mut().rev().find(|o| *o.0 == TokenKind::LBrace) {
                dedented = indent <= brace.2;
                deeper = indent > *brace.3.get_or_insert(indent);
            }
        }
        match t.kind {
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => {
                if open.is_empty() && indent == 1 {
                    odd = None;
                }
                open.push((&t.kind, line, indent, None));
            }
            TokenKind::RBrace => {
                while open.pop_if(|o| *o.0 != TokenKind::LBrace).is_some() {}
                if let Some((_, from, began, _)) = open.pop() {
                    if starts && odd.is_none() && began != indent {
                        odd = Some(if indent < began { ('{', from) } else { ('}', line) });
                    }
                    indent = began;
                }
            }
            TokenKind::RParen | TokenKind::RBracket => {
                if let Some(o) = open.pop_if(|o| *o.0 != TokenKind::LBrace) {
                    indent = o.2;
                }
            }
            _ => {}
        }
    }
    let last = tokens.last().map(|t| &t.kind);
    let at_end = last == Some(&TokenKind::Eof);
    let lone_else = last == Some(&TokenKind::Else);
    let left = open.iter().rev().find(|o| *o.0 == TokenKind::LBrace);
    match (left, odd) {
        (Some(_), Some(('{', from))) if dedented || at_end || lone_else => format!("; going by the indentation, the `{{` of line {from} is not closed"),
        (left, Some(('}', line))) if left.is_none() || deeper || lone_else => format!("; going by the indentation, the `}}` of line {line} is one too many"),
        (Some(&(_, from, ..)), _) if dedented || at_end => {
            format!("; going by the indentation, the `{{` of line {from} is not closed")
        }
        _ => String::new(),
    }
}

/// Read `block`, a branch (`what`), as a value: see `Parser::block_value`. The checker reads the
/// block of a `catch` so.
pub(crate) fn block_value(file_name: &str, block: Block, what: &str) -> Result<Expr, Diagnostic> {
    let mut stmts = block.stmts;
    let Some(last) = stmts.pop() else {
        return Err(Diagnostic::new(
            block.span,
            file_name,
            format!("{what} must end with a value"),
        ));
    };
    if matches!(last.kind, StmtKind::Return(_) | StmtKind::Break(_) | StmtKind::Continue(_) | StmtKind::Panic { .. }) {
        let at = last.span;
        stmts.push(last);
        return Ok(Expr { kind: ExprKind::Block { stmts, value: Box::new(Expr { kind: ExprKind::Left, span: at }) }, span: block.span });
    }
    let value = stmt_value(file_name, last, what)?;
    if stmts.is_empty() {
        return Ok(value);
    }
    Ok(Expr {
        kind: ExprKind::Block {
            stmts,
            value: Box::new(value),
        },
        span: block.span,
    })
}

/// The last line of a branch read as its value: an expression, or an `if` with an
/// `else`, a `match` or a block whose branches all end in a value.
fn stmt_value(file_name: &str, stmt: Stmt, what: &str) -> Result<Expr, Diagnostic> {
    let span = stmt.span;
    let kind = match stmt.kind {
        StmtKind::Expr(e) => return Ok(e),
        StmtKind::Block(b) => return block_value(file_name, b, what),
        StmtKind::If {
            cond,
            then_block,
            else_branch: Some(els),
        } => {
            let then_expr = block_value(file_name, then_block, "an 'if' expression branch")?;
            let else_expr = match *els {
                ElseBranch::Block(b) => block_value(file_name, b, "an 'if' expression branch")?,
                ElseBranch::ElseIf(s) => stmt_value(file_name, s, "an 'if' expression branch")?,
            };
            ExprKind::IfExpr {
                cond: Box::new(*cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }
        }
        StmtKind::If { else_branch: None, .. } => {
            return Err(Diagnostic::new(
                span,
                file_name,
                format!("{what} ends with an 'if' that has no 'else', so it has no value"),
            ));
        }
        StmtKind::Match { scrutinee, arms } => {
            let mut value_arms = Vec::with_capacity(arms.len());
            for arm in arms {
                value_arms.push(MatchExprArm {
                    value: block_value(file_name, arm.body, "a 'match' arm")?,
                    pattern: arm.pattern,
                    guard: arm.guard,
                    span: arm.span,
                });
            }
            ExprKind::MatchExpr {
                scrutinee: Box::new(scrutinee),
                arms: value_arms,
            }
        }
        _ => {
            return Err(Diagnostic::new(
                span,
                file_name,
                format!("{what} must end with a value"),
            ));
        }
    };
    Ok(Expr { kind, span })
}
