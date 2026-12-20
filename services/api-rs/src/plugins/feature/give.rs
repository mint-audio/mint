//! Work that one feature does for others: `gives` in its `plugin.json`. Mint is always in between, so a plugin never learns
//! where another one is.
use super::*;

/// Asks whoever does `word`, or only the plugin `by`. A file in the answer is one of that plugin's own, or it isn't there.
pub(super) async fn give(state: &State, word: &str, by: Option<&std::collections::BTreeSet<String>>, mut question: Value) -> Option<Value> {
    let kits = all(state).await;
    let kit = kits.iter().find(|kit| kit.works() && kit.feature.gives.contains(word) && by.is_none_or(|by| by.contains(&kit.program.id)))?;
    question["server"] = settings::for_plugin(&state.db, kit).await.ok()?;
    let _turn = timeout(TURN, kit.live.slots.clone().acquire_owned()).await.ok()?.ok()?;
    let mut answer = match kit.program.feature_ask(Question::Give, &json!({"work": word, "question": question, "server": question["server"]})).await {
        Ok(answer) if answer.is_object() => answer,
        Err(Refusal::Trouble(why)) => {
            kit.note(&state.db, ask::unreachable(&why)).await;
            return None;
        }
        _ => return None,
    };
    if let Some(file) = answer["file"].as_str() {
        let file = calls::own(&kit.program, std::path::Path::new(file));
        answer["file"] = json!(file?);
    }
    Some(answer)
}
