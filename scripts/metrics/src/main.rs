mod flow;

use flow::Flow;
use std::{error::Error, fs, path::Path, process::ExitCode};
use syn::{
    Block, Signature,
    visit::{self, Visit},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<ExitCode> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    std::env::set_current_dir(root)?;
    let mut count = 0;
    for dir in ["src", "tests", "scripts"] {
        count += scan(Path::new(dir))?;
    }
    eprintln!("{count} Rust metric violations");
    Ok(if count == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn scan(dir: &Path) -> Result<usize> {
    let mut count = 0;
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            count += scan(&path)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            count += check(&path)?;
        }
    }
    Ok(count)
}

fn check(path: &Path) -> Result<usize> {
    let source = fs::read_to_string(path)?;
    let file = syn::parse_file(&source)
        .map_err(|error| format!("{}:{}: {error}", path.display(), error.span().start().line))?;
    let mut report = Report { path, count: 0 };
    report.limit(1, "file", source.lines().count(), 500);
    report.visit_file(&file);
    Ok(report.count)
}

struct Report<'a> {
    path: &'a Path,
    count: usize,
}

impl Report<'_> {
    fn limit(&mut self, line: usize, metric: &str, value: usize, max: usize) {
        if value > max {
            println!("{}:{line}: {metric} {value} > {max}", self.path.display());
            self.count += 1;
        }
    }

    fn function(&mut self, sig: &Signature, block: &Block) {
        let flow = Flow::measure(block);
        let line = sig.ident.span().start().line;
        self.limit(line, "cyclomatic", flow.branches + 1, 10);
        self.limit(line, "weighted-ast", flow.weight, 15);
        self.limit(line, "nesting", flow.nesting, 3);
    }
}

impl<'ast> Visit<'ast> for Report<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.function(&item.sig, block);
        }
        visit::visit_trait_item_fn(self, item);
    }
}
