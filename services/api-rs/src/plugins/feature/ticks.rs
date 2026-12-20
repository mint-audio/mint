//! Work of features at set times. Mint keeps the times and remembers the last run, so what was missed while the server
//! was off is done once, late.
use super::*;
use chrono::{Datelike, Duration as Days, Local, NaiveDate, TimeZone};
use mint_sources::feature::{When, Work};

const TRIES: usize = 3;
const BETWEEN: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 60 });
/// Anything up to this is only Mint being busy.
const LATE: Days = Days::minutes(2);

/// On this day of the server's calendar. When the clocks go forward the minute may not exist; then it is an hour later.
fn on(day: NaiveDate, minute: u32) -> Option<DateTime<Utc>> {
    let time = day.and_hms_opt(minute / 60, minute % 60, 0)?;
    Local.from_local_datetime(&time).earliest().or_else(|| Local.from_local_datetime(&(time + Days::hours(1))).earliest()).map(|at| at.to_utc())
}

/// The last time it should have run by `now`, if that was after `last`, and the next time.
fn times(when: When, last: DateTime<Utc>, now: DateTime<Utc>) -> (Option<DateTime<Utc>>, DateTime<Utc>) {
    match when {
        When::Every(minutes) => {
            let step = Days::minutes(minutes.into());
            let runs = (now - last).num_seconds().max(0) / step.num_seconds().max(1);
            let due = last + Days::seconds(step.num_seconds() * runs);
            ((runs > 0).then_some(due), due + step)
        }
        When::At(minute, weekday) => {
            let today = now.with_timezone(&Local).date_naive();
            let at = |away: i64| Some(today + Days::days(away)).filter(|day| weekday.is_none_or(|wanted| day.weekday().num_days_from_monday() == wanted)).and_then(|day| on(day, minute));
            let before = (0..=8).filter_map(|away| at(-away)).find(|at| *at <= now);
            let next = (0..=8).filter_map(at).find(|at| *at > now).unwrap_or(now + Days::days(7));
            (before.filter(|at| *at > last), next)
        }
    }
}

fn last_of(ticks: &Value, id: &str) -> Option<DateTime<Utc>> { DateTime::from_timestamp_millis(ticks[id]["last"].as_i64()?) }

/// For the admin page. What has never run is counted from when the plugin came.
pub(super) fn view(feature: &Feature, ticks: &Value) -> Vec<Value> {
    let now = Utc::now();
    feature.schedule.iter().map(|work| {
        let seen = last_of(ticks, &work.id);
        let ran = seen.filter(|_| ticks[&work.id]["first"] != true);
        json!({"id": work.id, "name": work.name, "last": ran, "next": times(work.when, seen.unwrap_or(now), now).1, "trouble": ticks[&work.id]["trouble"]})
    }).collect()
}

async fn write_down(db: &PgPool, plugin: Uuid, id: &str, tick: Value) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO plugin_features(plugin_id,ticks) VALUES($1,jsonb_build_object($2::text,$3::jsonb)) ON CONFLICT (plugin_id) DO UPDATE SET ticks=plugin_features.ticks||excluded.ticks")
        .bind(plugin).bind(id).bind(tick).execute(db).await.map(drop)
}

pub(super) async fn run(state: &State, id: &str) {
    loop {
        let mut wait = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
        if let Some(kit) = find(state, id).await.ok().flatten().filter(Kit::works) {
            for work in &kit.feature.schedule {
                if let Ok(next) = look_at(state, &kit, work, Utc::now()).await { wait = wait.min((next - Utc::now()).to_std().unwrap_or_default()); }
            }
        }
        tokio::time::sleep(wait.max(Duration::from_millis(200))).await;
    }
}

/// Runs it if its time has come, and says when to look again.
async fn look_at(state: &State, kit: &Kit, work: &Work, now: DateTime<Utc>) -> Result<DateTime<Utc>, sqlx::Error> {
    let (db, plugin) = (&state.db, kit.plugin.id);
    let ticks: Option<Value> = sqlx::query_scalar("SELECT ticks FROM plugin_features WHERE plugin_id=$1").bind(plugin).fetch_optional(db).await?;
    let Some(last) = ticks.as_ref().and_then(|ticks| last_of(ticks, &work.id)) else {
        // It begins to count now.
        write_down(db, plugin, &work.id, json!({"last": now.timestamp_millis(), "first": true})).await?;
        return Ok(times(work.when, now, now).1);
    };
    let (due, next) = times(work.when, last, now);
    let Some(due) = due else { return Ok(next) };
    let mut said = Ok(());
    for turn in 0..TRIES {
        if turn > 0 { tokio::time::sleep(BETWEEN).await; }
        said = ask_for(state, kit, work, due, now - due > LATE).await;
        if said.is_ok() { break; }
    }
    // Counted from when it was due, so that the times stay the same.
    let done = match work.when { When::Every(_) => due, When::At(..) => now };
    write_down(db, plugin, &work.id, json!({"last": done.timestamp_millis(), "trouble": said.err()})).await?;
    Ok(next)
}

async fn ask_for(state: &State, kit: &Kit, work: &Work, due: DateTime<Utc>, late: bool) -> Result<(), String> {
    let _turn = kit.live.working.lock().await;
    let server = settings::for_plugin(&state.db, kit).await.map_err(|_| "Mint’s database didn’t answer.".to_owned())?;
    let question = json!({"id": work.id, "due": due.timestamp_millis(), "late": late, "server": server});
    match kit.program.feature_ask(Question::Tick, &question).await {
        Ok(_) => Ok(()),
        Err(Refusal::Trouble(why)) => Err(ask::unreachable(&why).to_owned()),
        Err(Refusal::Missing) => Err("It doesn’t know this work.".to_owned()),
        Err(Refusal::Said { error, .. }) => Err(error),
    }
}

/// "Run now". It counts as the last run.
pub(super) async fn run_now(AxumState(state): AxumState<State>, Path((id, tick)): Path<(String, String)>, headers: HeaderMap) -> Response {
    let work = async {
        admin_only(&state, &headers, true).await?;
        let kit = find(&state, &id).await.map_err(oops)?.filter(Kit::works).ok_or_else(gone)?;
        let work = kit.feature.schedule.iter().find(|work| work.id == tick).ok_or_else(gone)?;
        let now = Utc::now();
        let said = ask_for(&state, &kit, work, now, false).await;
        write_down(&state.db, kit.plugin.id, &work.id, json!({"last": now.timestamp_millis(), "trouble": said.as_ref().err()})).await.map_err(oops)?;
        match said {
            Ok(()) => Ok(reply(StatusCode::OK, json!({"ok": true}))),
            Err(why) => Err(reply(StatusCode::FAILED_DEPENDENCY, json!({"error": format!("{}: {why}", work.name)}))),
        }
    };
    work.await.unwrap_or_else(|response: Response| response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> { Local.with_ymd_and_hms(2026, 3, day, hour, minute, 0).unwrap().to_utc() }

    #[test]
    fn what_was_missed_is_due_once() {
        assert_eq!(times(When::Every(30), at(4, 10, 0), at(4, 10, 29)), (None, at(4, 10, 30)));
        assert_eq!(times(When::Every(30), at(4, 10, 0), at(4, 12, 10)), (Some(at(4, 12, 0)), at(4, 12, 30)));
        let nightly = When::At(4 * 60, None);
        assert_eq!(times(nightly, at(4, 5, 0), at(4, 23, 0)), (None, at(5, 4, 0)));
        assert_eq!(times(nightly, at(4, 5, 0), at(8, 3, 0)), (Some(at(7, 4, 0)), at(8, 4, 0)));
        // The 8th of March 2026 is a Sunday.
        let sundays = When::At(18 * 60, Some(6));
        assert_eq!(times(sundays, at(4, 5, 0), at(8, 17, 59)), (None, at(8, 18, 0)));
        assert_eq!(times(sundays, at(4, 5, 0), at(10, 9, 0)), (Some(at(8, 18, 0)), at(15, 18, 0)));
    }
}
