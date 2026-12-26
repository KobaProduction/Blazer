use super::Flow;

fn measure(body: &str) -> Flow {
    Flow::measure(&syn::parse_str(body).unwrap())
}

#[test]
fn nested_conditions_add_depth_but_chains_do_not() {
    let flow = measure("{ if a { if b {} } else if c && d {} }");
    assert_eq!((flow.branches + 1, flow.weight, flow.nesting), (5, 5, 2));
}

#[test]
fn guards_and_let_else_add_decisions() {
    let flow = measure("{ let Some(x) = a else { return }; match x { 0 if b => (), _ => () } }");
    assert_eq!((flow.branches + 1, flow.weight, flow.nesting), (4, 3, 1));
}

#[test]
fn ignores_literals_comments_and_inner_function_bodies() {
    let flow = measure(r#"{ fn inner() { if a {} } let _ = "match"; /* while */ }"#);
    assert_eq!(flow, Flow::default());
}

#[test]
fn loops_and_short_circuits_reach_limits() {
    let flow = measure("{ while a { for b in c { if d || e {} } } }");
    assert_eq!((flow.branches + 1, flow.weight, flow.nesting), (5, 7, 3));
}
