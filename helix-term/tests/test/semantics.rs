use helix_term::{application::Application, ui::semantics::Texts};
use osc508::{Action, ActionKind, Element};

use super::*;

/// Describes the current view, as when it's drawn.
fn describe(texts: &mut Texts, app: &Application) -> Element {
    let (view, doc) = helix_view::current_ref!(app.editor);
    texts.describe(doc, view, app.editor.mode())
}

/// Puts the caret somewhere and scrolls to it.
fn move_to(app: &mut Application, pos: usize) {
    let (view, doc) = helix_view::current!(app.editor);
    let id = view.id;
    doc.set_selection(id, Selection::point(pos));
    app.editor.ensure_cursor_in_view(id);
}

fn set_value(element: &Element, value: String) -> Action {
    Action::new(element.key.clone(), ActionKind::SetValue(value))
}

#[tokio::test(flavor = "multi_thread")]
async fn set_value_keeps_the_rest_of_a_long_line() -> anyhow::Result<()> {
    let line = "a".repeat(20_000);
    let file = helpers::temp_file_with_contents(format!("{line}\n"))?;
    let mut app = AppBuilder::new().with_file(file.path(), None).build()?;
    move_to(&mut app, line.len() - 1);

    let mut texts = Texts::default();
    let element = describe(&mut texts, &app);
    let value = element.value.clone().unwrap();
    assert!(value.len() < line.len());
    // The caret is on the last character before the line break.
    assert_eq!(element.selection.unwrap().focus, value.len() - 2);

    let action = set_value(&element, format!("b{value}"));
    assert!(texts.act(&action, &mut app.editor));
    let before = line.len() + 1 - value.len();
    let expected = format!("{}b{value}", &line[..before]);
    assert_eq!(helix_view::doc!(app.editor).text(), &expected);

    // The text has changed since it was described.
    assert!(!texts.act(&action, &mut app.editor));
    assert_eq!(helix_view::doc!(app.editor).text(), &expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn set_value_keeps_the_line_endings() -> anyhow::Result<()> {
    let file = helpers::temp_file_with_contents("one\r\ntwo\r\n")?;
    let mut app = AppBuilder::new().with_file(file.path(), None).build()?;
    let mut texts = Texts::default();
    let element = describe(&mut texts, &app);
    // The terminal is sent spaces for control characters.
    let action = set_value(&element, "one \nnew\ntwo \n".into());
    assert!(texts.act(&action, &mut app.editor));
    assert_eq!(helix_view::doc!(app.editor).text(), "one\r\nnew\r\ntwo\r\n");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn set_selection_counts_from_the_text_that_was_sent() -> anyhow::Result<()> {
    let file = helpers::temp_file_with_contents("line\n".repeat(1_000))?;
    let mut app = AppBuilder::new().with_file(file.path(), None).build()?;
    move_to(&mut app, 4_995);

    let mut texts = Texts::default();
    let element = describe(&mut texts, &app);
    let value = element.value.unwrap();
    let selection = osc508::Selection {
        anchor: value.len() - 10,
        focus: value.len() - 6,
    };
    let action = Action::new(element.key, ActionKind::SetSelection(selection));
    assert!(texts.act(&action, &mut app.editor));
    let (view, doc) = helix_view::current_ref!(app.editor);
    assert_eq!(doc.selection(view.id), &Selection::single(4_990, 4_994));
    Ok(())
}
