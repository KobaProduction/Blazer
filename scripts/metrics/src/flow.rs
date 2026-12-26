use syn::{
    BinOp, Expr,
    visit::{self, Visit},
};

#[cfg(test)]
mod tests;

#[derive(Default, Debug, PartialEq)]
pub struct Flow {
    pub branches: usize,
    pub weight: usize,
    pub nesting: usize,
    depth: usize,
}

impl Flow {
    pub fn measure(block: &syn::Block) -> Self {
        let mut flow = Flow::default();
        flow.visit_block(block);
        flow
    }

    fn enter(&mut self, decisions: usize) {
        self.branches += decisions;
        self.depth += 1;
        self.weight += decisions + self.depth - 1;
        self.nesting = self.nesting.max(self.depth);
    }

    fn visit_condition(&mut self, node: &syn::ExprIf) {
        self.enter(1);
        self.visit_expr(&node.cond);
        self.visit_block(&node.then_branch);
        if let Some((_, other)) = &node.else_branch {
            let chained = usize::from(matches!(**other, Expr::If(_)));
            self.depth -= chained;
            self.visit_expr(other);
            self.depth += chained;
        }
        self.depth -= 1;
    }
}

impl<'ast> Visit<'ast> for Flow {
    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.visit_condition(node);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        let decisions = match expr {
            Expr::ForLoop(_) | Expr::While(_) | Expr::Loop(_) => 1,
            Expr::Match(m) => m.arms.len().saturating_sub(1),
            _ => {
                self.branches += usize::from(is_short_circuit(expr));
                self.weight += usize::from(is_short_circuit(expr));
                return visit::visit_expr(self, expr);
            }
        };
        self.enter(decisions);
        visit::visit_expr(self, expr);
        self.depth -= 1;
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.branches += usize::from(arm.guard.is_some());
        self.weight += usize::from(arm.guard.is_some());
        visit::visit_arm(self, arm);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        let diverges = local
            .init
            .as_ref()
            .is_some_and(|init| init.diverge.is_some());
        if diverges {
            self.enter(1);
        }
        visit::visit_local(self, local);
        self.depth -= usize::from(diverges);
    }
}

fn is_short_circuit(expr: &Expr) -> bool {
    matches!(expr, Expr::Binary(b) if matches!(b.op, BinOp::And(_) | BinOp::Or(_)))
}
