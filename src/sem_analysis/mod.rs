use core::panic;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    dbg,
    fmt::{self},
    format, write,
};

use indexmap::IndexMap;

use crate::{
    Ir::{
        Stmt,
        expr::{Expr, ExprType, UnaryOp},
        r#gen::{FuncData, StructData},
        sem_analysis::*,
        shared::TypeContext,
        stmt::{EnumData, EnumVariant, StmtType, StructField, Type},
    },
    shared::{check_module_name, check_types, is_number, substitute_type, type_name},
    tokenizer::TokenType,
};

mod comptime;
pub mod sem_expr;
mod sem_stmt;

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SemanticError::EmptyArray => write!(
                f,
                "Cannot initialize an empty array without a specific type."
            ),
            SemanticError::UndeclaredVariable(name) => {
                write!(f, "Cannot find variable '{}' in this scope.", name)
            }
            SemanticError::UndeclaredFunction(name) => {
                write!(f, "Cannot find function '{}' in this scope.", name)
            }
            SemanticError::UndeclaredStruct(name) => {
                write!(f, "Cannot find struct '{}' in this scope.", name)
            }
            SemanticError::UndeclaredField(struct_name, field_name) => write!(
                f,
                "Struct '{}' has no field named '{}'.",
                struct_name, field_name
            ),
            SemanticError::BreakOutsideOfLoop => {
                write!(f, "Break outside of loop")
            }
            SemanticError::ContinueOutsideOfLoop => {
                write!(f, "Continue outside of loop")
            }
            SemanticError::UnkownType(name) => {
                write!(f, "Unkown type '{}'", name)
            }
            SemanticError::FunctionArgsMismatch {
                func_name,
                expected,
                got,
            } => {
                write!(
                    f,
                    "Function '{}' expected {} args, but got {}",
                    func_name, expected, got
                )
            }
            SemanticError::NoFoundFuncOverload(name) => {
                write!(
                    f,
                    "No overload for function '{}' matches the provided argument types.",
                    name
                )
            }
            SemanticError::AlreadyDeclared(name) => {
                write!(f, "The name '{}' is already defined in this scope.", name)
            }
            SemanticError::VoidVariable(name) => write!(
                f,
                "Variable '{}' cannot be declared with type 'void'.",
                name
            ),
            SemanticError::ArrayTooLarge {
                arr_name,
                expected,
                got,
            } => write!(
                f,
                "Array '{}' expects {} elements, but got {}.",
                arr_name, expected, got
            ),
            SemanticError::TypeMismatch { expected, got } => write!(
                f,
                "Type mismatch: expected {:?}, found {:?}.",
                expected, got
            ),
            SemanticError::StructCountMismatch {
                struct_name,
                expected,
                got,
            } => write!(
                f,
                "Struct '{}' expects {} fields, but got {}.",
                struct_name, expected, got
            ),
            SemanticError::StructTypeMismatch {
                struct_name,
                expected,
                got,
            } => write!(
                f,
                "Type mismatch in struct '{}' initialization: expected {:?}, found {:?}.",
                struct_name, expected, got
            ),
            SemanticError::StructNameNotFound { struct_name, got } => write!(
                f,
                "Invalid field '{}' provided when initializing struct '{}'.",
                got, struct_name
            ),
            SemanticError::ReturnTypeMismatch { expected, got } => write!(
                f,
                "Return type mismatch: expected {:?}, found {:?}.",
                expected, got
            ),
            SemanticError::NotAPointer(ty) => write!(
                f,
                "Type {:?} cannot be dereferenced. It is not a pointer.",
                ty
            ),
            SemanticError::NotIndexable(ty) => {
                write!(f, "Type {:?} is not an array and cannot be indexed.", ty)
            }
            SemanticError::NotAStruct(ty) => write!(
                f,
                "Type {:?} is not a struct and has no fields to access.",
                ty
            ),
            SemanticError::InvalidArrayIndex(ty) => write!(
                f,
                "Cannot index an array with type {:?}. Expected an integer.",
                ty
            ),
            SemanticError::NonArrayIndex(ty) => write!(f, "Type {:?} cannot be indexed.", ty),
            SemanticError::MatchTypeMismatch { expected, got } => write!(
                f,
                "Match arms have incompatible types: expected {:?}, found {:?}.",
                expected, got
            ),
            SemanticError::InvalidUnary { op, ty } => {
                write!(f, "Cannot apply unary operator {:?} to type {:?}.", op, ty)
            }
            SemanticError::InvalidBinary { op, left, right } => write!(
                f,
                "Cannot apply binary operator {:?} to types {:?} and {:?}.",
                op, left, right
            ),
            SemanticError::CastError { before, after } => write!(
                f,
                "Invalid cast: cannot cast from type {:?} to {:?}.",
                before, after
            ),
            SemanticError::MatchExprUnsuported(ty) => {
                write!(f, "Cannot match on type {:?}. Not supported.", ty)
            }
            _ => {
                write!(f, "{:?}", self)
            }
        }
    }
}

const TAG_SIZE: usize = 8;

impl<'a> TypeContext for Analyzer<'a> {
    fn resolve_call(
        &self,
        name: &String,
        args: &Vec<Expr>,
        generics: &Vec<Type>,
    ) -> Option<(FuncData, usize)> {
        let vec_func_data = self.get_function(name)?;
        if vec_func_data.len() < 1 {
            self.print_error(self.type_to_error(SemanticError::UndeclaredFunction(name.clone())));
            return None;
        }
        let precomputed_args: Vec<(&Expr, Type)> = args
            .iter()
            .map(|expr| expr.get_type(self).map(|ty| (expr, ty)))
            .collect::<Option<Vec<_>>>()?;

        let found_overload = vec_func_data.iter().enumerate().find(|(_, func)| {
            if func.args.len() != precomputed_args.len() {
                return false;
            }

            let matches: Option<Vec<bool>> = precomputed_args
                .iter()
                .enumerate()
                .map(|(i, (expr, expr_ty))| {
                    let param_ty = &func.args[i].ty;

                    let map = self.build_generic_map(&func.generic, generics)?;
                    let expr_ty_mapped = self.generic_to_ty(expr_ty, &map);
                    let param_ty_mapped = self.generic_to_ty(param_ty, &map);

                    let param_ty_mono = self.ensure_monomorphized(&param_ty_mapped)?;
                    let expr_ty_mono = self.ensure_monomorphized(&expr_ty_mapped)?;
                    Some(match &expr.ty {
                        ExprType::Number(_) => is_number(&param_ty_mono),
                        _ => check_types(&expr_ty_mono, &param_ty_mono),
                    })
                })
                .collect();

            matches.is_some_and(|results| results.into_iter().all(|matches| matches))
        });

        match found_overload {
            Some((overload_pos, func_data)) => Some((func_data.clone(), overload_pos)),
            None => {
                let has_matching_arg_count =
                    vec_func_data.iter().any(|f| f.args.len() == args.len());
                if !has_matching_arg_count {
                    let expected_hint = vec_func_data.first().map_or(0, |f| f.args.len());

                    self.print_error(self.type_to_error(SemanticError::FunctionArgsMismatch {
                        func_name: name.clone(),
                        expected: expected_hint,
                        got: args.len(),
                    }));
                } else {
                    self.print_error(
                        self.type_to_error(SemanticError::NoFoundFuncOverload(name.clone())),
                    );
                }
                return None;
            }
        }
    }

    fn monomorphize_struct(&self, def: &StructData, type_args: &Vec<Type>) -> Option<Type> {
        let mangled = format!(
            "{}__{}",
            def.name,
            type_args
                .iter()
                .map(|t| type_name(t))
                .collect::<Vec<_>>()
                .join("_")
        );
        if self.structs.borrow().contains_key(&mangled) {
            return Some(Type::Struct(mangled.clone()));
        }

        // substitute types in fields and recompute offsets
        let mut offset = 0;
        let fields: Vec<StructField> = def
            .elements
            .iter()
            .map(|f| {
                let concrete_ty = substitute_type(&f.1.ty, &def.generic_type, type_args);
                let field_size = self.type_size(&concrete_ty)?;

                let field = StructField {
                    name: f.1.name.clone(),
                    ty: concrete_ty,
                    offset,
                };

                offset += field_size;
                Some(field)
            })
            .collect::<Option<Vec<_>>>()?;

        let size = self.compute_struct_size(&fields)?;
        self.structs.borrow_mut().insert(
            mangled.clone(),
            StructData {
                generic_type: Vec::new(),
                name: mangled.clone(),
                elements: fields.iter().map(|f| (f.name.clone(), f.clone())).collect(),
                size, // total size
            },
        );
        return Some(Type::Struct(mangled));
    }

    fn field_alignment(&self, ty: &Type) -> Option<usize> {
        match ty {
            Type::Struct(name) => {
                let s = self.structs.borrow().get(name).cloned().unwrap();
                return s
                    .elements
                    .values()
                    .map(|f| self.field_alignment(&f.ty))
                    .collect::<Option<Vec<_>>>()?
                    .into_iter()
                    .max();
            }
            Type::Enum(name, _) => {
                let e = self.enums.borrow().get(name).cloned().unwrap();
                let variant_align = e
                    .variants
                    .values()
                    .flat_map(|v| v.args.iter())
                    .map(|f| self.field_alignment(&f.ty))
                    .collect::<Option<Vec<_>>>()?
                    .into_iter()
                    .max();

                Some(8usize.max(variant_align?))
            }
            _ => self.type_size(ty), // primitives: size == alignment
        }
    }

    fn monomorphize_enum(&self, def: &EnumData, type_args: &Vec<Type>) -> Option<Type> {
        let mangled = format!(
            "{}__{}",
            def.name,
            type_args
                .iter()
                .map(|t| type_name(t))
                .collect::<Vec<_>>()
                .join("_")
        );

        if self.enums.borrow().contains_key(&mangled) {
            return Some(Type::Enum(mangled.clone(), None));
        }

        let mut new_variants = HashMap::new();
        for (var_name, variant) in def.variants.iter() {
            let new_args: Vec<StructField> = variant
                .args
                .iter()
                .map(|arg| StructField {
                    name: arg.name.clone(),
                    ty: substitute_type(&arg.ty, &def.generic_type, type_args),
                    // the tag offest
                    offset: arg.offset + 8,
                })
                .collect();
            new_variants.insert(
                var_name.clone(),
                EnumVariant {
                    name: variant.name.clone(),
                    tag: variant.tag,
                    args: new_args,
                    size: 0,
                },
            );
        }
        self.enums.borrow_mut().insert(
            mangled.clone(),
            EnumData {
                name: mangled.clone(),
                generic_type: Vec::new(),
                variants: new_variants,
                size: 0,
            },
        );
        return Some(Type::Enum(mangled, None));
    }

    fn ensure_monomorphized(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::GenericInst(name, type_args) => {
                let mangled = type_name(ty);
                if self.structs.borrow().contains_key(&mangled) {
                    return Some(Type::Struct(mangled.clone()));
                }
                if self.enums.borrow().contains_key(&mangled) {
                    return Some(Type::Enum(mangled.clone(), None));
                }

                let struct_def = self.structs.borrow().get(name).cloned();
                let enum_def = self.enums.borrow().get(name).cloned();

                if let Some(struct_def) = struct_def {
                    return Some(self.monomorphize_struct(&struct_def, type_args)?);
                } else if let Some(enum_def) = enum_def {
                    return Some(self.monomorphize_enum(&enum_def, type_args)?);
                } else {
                    self.print_error(
                        self.type_to_error(SemanticError::UnkownGeneric(name.clone())),
                    );
                    None
                }
            }
            Type::Pointer(inner) => {
                let ty = self.ensure_monomorphized(inner)?;
                Some(Type::Pointer(Box::new(ty)))
            }
            Type::Array(inner, size) => {
                let ty = self.ensure_monomorphized(inner)?;
                Some(Type::Array(Box::new(ty), *size))
            }
            _ => Some(ty.clone()),
        }
    }
}

impl<'a> Analyzer<'a> {
    pub fn new(stmts: &'a mut Vec<Stmt>, target_os: String) -> Self {
        Self {
            stmts,
            generics: RefCell::new(HashMap::new()),
            had_error: Cell::new(false),
            scopes: RefCell::new(vec![HashMap::new()]), // start with global scope
            functions: HashMap::new(),
            computing: RefCell::new(HashSet::new()),
            break_stack: Vec::new(),
            contniue_stack: Vec::new(),
            target_os,
            structs: RefCell::new(HashMap::new()),
            current_file: String::new(),
            line: 0,
            col: 0,
            current_module: None,
            global_vars: HashMap::new(),
            enums: RefCell::new(HashMap::new()),
            generic_func: HashMap::new(),
            current_ret_type: Type::Unknown,
        }
    }

    pub fn compute_struct_size(&self, fields: &Vec<StructField>) -> Option<usize> {
        let mut offset = 0;
        let mut max_align = 1;

        for field in fields {
            let ty = self.ensure_monomorphized(&field.ty)?;
            let align = self.field_alignment(&ty)?;
            let size = self.type_size(&ty)?;

            offset = (offset + align - 1) & !(align - 1);
            offset += size;

            if align > max_align {
                max_align = align;
            }
        }

        Some((offset + max_align - 1) & !(max_align - 1))
    }
    fn arg_matches_param(
        &self,
        expr: &Expr,
        param_ty: &Type,
        map: &HashMap<String, Type>,
    ) -> Option<Result<(), (Type, Type)>> {
        let expr_ty = expr.get_type(self)?;
        let expr_ty = self.generic_to_ty(&expr_ty, map);
        let param_ty = self.generic_to_ty(param_ty, map);

        let expr_ty = self.ensure_monomorphized(&expr_ty)?;
        let param_ty = self.ensure_monomorphized(&param_ty)?;

        let ok = match &expr.ty {
            ExprType::Number(_) => matches!(param_ty, Type::GenericType(_)) || is_number(&param_ty),
            ExprType::Unary { op, expr: inner }
                if matches!(op, UnaryOp::Neg) && matches!(&inner.ty, ExprType::Number(_)) =>
            {
                matches!(param_ty, Type::GenericType(_)) || is_number(&param_ty)
            }
            _ => check_types(&expr_ty, &param_ty),
        };

        Some(if ok { Ok(()) } else { Err((param_ty, expr_ty)) })
    }

    pub fn type_size(&self, ty: &Type) -> Option<usize> {
        match ty {
            Type::Primitive(token) => match token {
                TokenType::I8 | TokenType::U8 => Some(1),
                TokenType::I16 | TokenType::U16 => Some(2),
                TokenType::I32 | TokenType::U32 => Some(4),
                TokenType::I64 | TokenType::U64 => Some(8),
                _ => panic!("Unsupported primitive type: {:?}", token),
            },
            Type::Pointer(_) => Some(8),
            Type::Array(elem_type, _count) => self.type_size(elem_type),
            Type::Struct(name) => self.ensure_struct_sized(name),
            Type::Named(name) => {
                if self.structs.borrow().contains_key(name) {
                    self.ensure_struct_sized(name)
                } else if self.enums.borrow().contains_key(name) {
                    self.ensure_enum_sized(name)
                } else {
                    panic!("unknown type: {}", name);
                }
            }
            Type::GenericInst(_str, _ty) => panic!("generic inst isnt monomorphized"),
            Type::GenericType(_name) => {
                // TODO: make the self.generic the same as in gen and fix this
                Some(8)
            }
            Type::Enum(name, _) => self.ensure_enum_sized(name),
            Type::Unknown | Type::MacroPlaceholder(_) => {
                self.print_error(
                    self.type_to_error(SemanticError::UnkownType("unkown type idk".to_string())),
                );
                panic!("unkown type")
            }
        }
    }

    pub fn print_error(&self, err: Error) {
        eprintln!("\x1b[31;1merror\x1b[0m: \x1b[1m{}\x1b[0m", err.ty);
        eprintln!(
            "  \x1b[34;1m-->\x1b[0m {}:{}:{}",
            err.file, err.line, err.col
        );

        self.had_error.set(true);
    }

    pub fn build_generic_map(
        &self,
        generic_names: &Vec<String>,
        concrete_types: &Vec<Type>,
    ) -> Option<HashMap<String, Type>> {
        if generic_names.len() > concrete_types.len() {
            return None;
        }

        let existing_map = self.generics.borrow();

        Some(
            generic_names
                .iter()
                .cloned()
                .zip(
                    concrete_types
                        .iter()
                        .map(|t| self.generic_to_ty(t, &existing_map)),
                )
                .collect(),
        )
    }

    pub fn find_overload(
        &self,
        vec_func_data: &Vec<FuncData>,
        args: &Vec<Expr>,
        generics: &Vec<Type>,
        name: &String,
    ) -> Option<(usize, FuncData)> {
        let res = vec_func_data
            .iter()
            .enumerate()
            .find(|(_, func)| {
                if func.args.len() != args.len() {
                    return false;
                }

                args.iter().enumerate().all(|(i, expr)| {
                    let expr_ty = match expr.get_type(self) {
                        Some(ty) => ty,
                        None => return false,
                    };

                    let param_ty = &func.args[i].ty;
                    let map = self.build_generic_map(&func.generic, generics);
                    let map = if map.is_none() {
                        return false;
                    } else {
                        map.unwrap()
                    };
                    let expr_ty = self.generic_to_ty(&expr_ty, &map);
                    let param_ty = self.generic_to_ty(param_ty, &map);

                    let expr_ty = match self.ensure_monomorphized(&expr_ty) {
                        Some(ty) => ty,
                        None => return false,
                    };

                    let param_ty = match self.ensure_monomorphized(&param_ty) {
                        Some(ty) => ty,
                        None => return false,
                    };

                    match &expr.ty {
                        ExprType::Number(_) => {
                            matches!(param_ty, Type::GenericType(_)) || is_number(&param_ty)
                        }

                        ExprType::Unary { op, expr: inner }
                            if matches!(op, UnaryOp::Neg)
                                && matches!(&inner.ty, ExprType::Number(_)) =>
                        {
                            matches!(param_ty, Type::GenericType(_)) || is_number(&param_ty)
                        }

                        _ => check_types(&expr_ty, &param_ty),
                    }
                })
            })
            .map(|(pos, func)| (pos, func.clone()));
        if res.is_none() {
            self.print_error(self.type_to_error(SemanticError::NoFoundFuncOverload(name.clone())));
        }
        return res;
    }

    fn ensure_struct_sized(&self, name: &str) -> Option<usize> {
        if let Some(existing) = self.structs.borrow().get(name) {
            if existing.size > 0 {
                return Some(existing.size);
            }
        }

        if self.computing.borrow().contains(name) {
            self.print_error(self.type_to_error(SemanticError::RecursiveStruct(name.to_string())));
            return None;
        }
        self.computing.borrow_mut().insert(name.to_string());

        let raw_fields: Vec<StructField> = self
            .structs
            .borrow()
            .get(name)
            .unwrap()
            .elements
            .values()
            .cloned()
            .collect();

        let size = self.compute_struct_size(&raw_fields)?;

        let mut offset = 0;
        let mut computed_fields = Vec::new();
        for f in raw_fields {
            let ty = self.ensure_monomorphized(&f.ty)?;
            let align = self.field_alignment(&ty)?;
            let field_size = self.type_size(&ty)?;
            offset = (offset + align - 1) & !(align - 1);
            computed_fields.push(StructField { offset, ty, ..f });
            offset += field_size;
        }
        {
            let mut structs = self.structs.borrow_mut();
            let entry = structs.get_mut(name)?;
            entry.elements = computed_fields
                .iter()
                .map(|f| (f.name.clone(), f.clone()))
                .collect();
            entry.size = size;
        }

        self.computing.borrow_mut().remove(name);
        Some(size)
    }

    fn check_generic_count(&self, got: usize, required: usize) -> Option<bool> {
        if got != required {
            self.print_error(
                self.type_to_error(SemanticError::GenericArgCountMismtach { got, required }),
            );
            return None;
        }
        return Some(true);
    }

    fn ensure_enum_sized(&self, name: &str) -> Option<usize> {
        if let Some(existing) = self.enums.borrow().get(name) {
            if existing.size > 0 {
                return Some(existing.size);
            }
        }

        if self.computing.borrow().contains(name) {
            self.print_error(self.type_to_error(SemanticError::RecursiveEnum(name.to_string())));
            return None;
        }
        self.computing.borrow_mut().insert(name.to_string());

        let raw_variants: HashMap<String, EnumVariant> =
            self.enums.borrow().get(name)?.variants.clone();

        let mut max_size = TAG_SIZE; // tag size
        let mut computed_variants = HashMap::new();
        for (var_name, variant) in raw_variants {
            let mut offset = TAG_SIZE;
            let mut computed_args = Vec::new();
            for arg in variant.args {
                let field_size = self.type_size(&arg.ty)?;
                computed_args.push(StructField { offset, ..arg });
                offset += field_size;
            }
            let variant_size = offset;
            if variant_size > max_size {
                max_size = variant_size;
            }
            computed_variants.insert(
                var_name.clone(),
                EnumVariant {
                    args: computed_args,
                    size: variant_size,
                    ..variant
                },
            );
        }

        {
            let mut enums = self.enums.borrow_mut();
            let entry = enums.get_mut(name)?;
            entry.variants = computed_variants;
            entry.size = max_size;
        }

        self.computing.borrow_mut().remove(name);
        Some(max_size)
    }

    pub fn reg_inits(&mut self, stmts: &'a Vec<Stmt>) {
        for stmt in stmts.iter() {
            self.check_init(stmt);
        }

        let struct_names: Vec<String> = self.structs.borrow().keys().cloned().collect();
        for name in struct_names {
            self.ensure_struct_sized(&name);
        }

        let enum_names: Vec<String> = self.enums.borrow().keys().cloned().collect();
        for name in enum_names {
            self.ensure_enum_sized(&name);
        }
    }

    pub fn check_init(&mut self, stmt: &'a Stmt) {
        self.current_file = stmt.file.clone();
        self.line = stmt.line;
        match &stmt.ty {
            StmtType::Module { name, code } => {
                self.current_module = Some(name.clone());
                if let StmtType::Block(stmts) = &code.ty {
                    self.reg_inits(stmts);
                }
                self.current_module = None;
            }
            StmtType::GenericInitFunc {
                name,
                generic_types,
                args,
                ret_type,
                data: _,
            } => {
                let func_data = FuncData {
                    args: args.clone(),
                    generic: generic_types.clone(),
                    return_type: ret_type.clone(),
                    current_module: self.current_module.clone(),
                };
                let name = check_module_name(&self.current_module, name);
                self.functions
                    .entry(name.clone())
                    .or_insert_with(Vec::new)
                    .push(func_data);
                self.generic_func.insert(name.clone(), stmt.clone());
            }
            StmtType::InitFunc {
                name,
                args,
                ret_type,
                ..
            } => {
                let func_data = FuncData {
                    args: args.clone(),
                    generic: Vec::new(),
                    current_module: self.current_module.clone(),
                    return_type: ret_type.clone(),
                };
                let name = check_module_name(&self.current_module, name);
                self.functions
                    .entry(name.clone())
                    .or_insert_with(Vec::new)
                    .push(func_data);
            }
            StmtType::ExternFn(data) => match &data.ty {
                StmtType::InitFunc {
                    name,
                    generic_types: _,
                    args,
                    ret_type,
                    data: _,
                } => {
                    let func_data = FuncData {
                        args: args.clone(),
                        generic: Vec::new(),
                        current_module: self.current_module.clone(),
                        return_type: ret_type.clone(),
                    };
                    self.functions
                        .entry(name.clone())
                        .or_insert_with(Vec::new)
                        .push(func_data);
                }
                _ => {}
            },
            StmtType::InitStruct(data) => {
                // register shape only — no size computation yet
                let fields = data
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.clone()))
                    .collect::<IndexMap<_, _>>();

                let struct_data = StructData {
                    name: data.name.clone(),
                    generic_type: data.generic_type.clone(),
                    size: 0, // placeholder
                    elements: fields,
                };
                self.structs
                    .borrow_mut()
                    .insert(data.name.clone(), struct_data);
            }
            StmtType::InitEnum {
                name,
                variants,
                generic_types,
            } => {
                // register shape only — no size computation yet
                let enum_data = EnumData {
                    name: name.clone(),
                    generic_type: generic_types.clone(),
                    variants: variants.clone(),
                    size: 0, // placeholder
                };
                self.enums.borrow_mut().insert(name.clone(), enum_data);
            }
            StmtType::Comptime(comp_time) => {
                self.check_comptime(comp_time);
            }

            _ => {}
        }
    }

    pub fn generic_to_ty(&self, ty: &Type, type_map: &HashMap<String, Type>) -> Type {
        match ty {
            Type::GenericType(name) => type_map.get(name).cloned().unwrap_or(ty.clone()),
            Type::Array(arr_ty, size) => {
                let res = self.generic_to_ty(arr_ty, type_map);
                Type::Array(Box::new(res), *size)
            }
            Type::Pointer(ptr_ty) => {
                let res = self.generic_to_ty(ptr_ty, type_map);
                Type::Pointer(Box::new(res))
            }
            Type::GenericInst(name, type_args) => {
                let resolved_args: Vec<Type> = type_args
                    .iter()
                    .map(|arg| self.generic_to_ty(arg, type_map))
                    .collect();
                Type::GenericInst(name.clone(), resolved_args)
            }
            _ => ty.clone(),
        }
    }

    pub fn check_inits(&mut self) {
        for stmt in self.stmts.iter() {
            self.check_init(stmt);
        }
    }

    pub fn type_to_error(&self, error_ty: SemanticError) -> Error {
        Error {
            ty: error_ty,
            file: self.current_file.clone(),
            line: self.line,
            col: self.col,
        }
    }

    pub fn lookup(&self, expected_name: &String) -> Option<Type> {
        for i in self.scopes.borrow().iter() {
            for (name, ty) in i {
                if name == expected_name {
                    return Some(ty.clone());
                }
            }
        }
        if let Some(global_data) = self.global_vars.get(expected_name) {
            return Some(global_data.clone());
        }
        return None;
    }

    pub fn get_function(&self, name: &String) -> Option<Vec<FuncData>> {
        let func_data = self.functions.get(name);
        if func_data.is_some() {
            return Some(func_data.unwrap().to_vec());
        } else {
            self.print_error(self.type_to_error(SemanticError::UndeclaredFunction(name.clone())));
            None
        }
    }

    pub fn add_var(&self, name: String, ty: Type) {
        let mut scope = self.scopes.borrow_mut();
        let map = scope.last_mut().unwrap();
        map.insert(name, ty);
    }

    pub fn look_stmt(&self, stmt: &Stmt) -> Option<Type> {
        match &stmt.ty {
            StmtType::Declaration(decl) => {
                if let Some(init) = &decl.initializer {
                    init.get_type(self)?;
                }
                let ty = self.ensure_monomorphized(&decl.ty)?;
                self.scopes
                    .borrow_mut()
                    .last_mut()?
                    .insert(decl.name.clone(), ty);
                return Some(decl.ty.clone());
            }

            StmtType::ExprStmt(expr) => {
                if let ExprType::Block { stmts, .. } = &expr.ty {
                    self.scopes.borrow_mut().push(HashMap::new());
                    for stmt in stmts {
                        self.look_stmt(stmt)?;
                    }
                    let res_ty = self.look_stmt(stmts.last()?)?;
                    self.scopes.borrow_mut().pop();
                    return Some(res_ty);
                } else {
                    return Some(expr.get_type(self)?);
                }
            }

            StmtType::Assignment { value, .. } => {
                return Some(value.get_type(self)?);
            }

            _ => {
                return None;
            }
        }
    }

    pub fn check_code(&mut self) {
        self.reg_inits(self.stmts);
        // checking of every stmt
        for i in self.stmts.iter() {
            self.check_stmt(i);
        }
    }
}
