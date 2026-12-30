//! Who somebody is that a plugin names, and whom it hears of. Other apps know people by who they are at Stem, or by an
//! email address. Anybody can type any address when they sign up here, so one only counts if Mint knows whose it is.
use super::*;
use apothecary_link::Person;

/// Of `u`: an administrator looked at the request and let this person in with the address, or it is an administrator.
/// Who came in with an invite was approved the moment the account was made, or by nobody if they had asked before
/// (`browser_accounts::accept_invite`), and nobody looked at what they typed.
const KNOWN: &str = "(u.role='admin' OR (u.approved_by IS NOT NULL AND u.approved_at>u.created_at+interval '10 seconds'))";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Member { pub id: Uuid, pub name: String }

/// The Stem that people sign in with here. What it says about somebody counts, and nobody else's word.
fn issuer(state: &State) -> Option<&str> { state.stem.as_ref().map(|stem| stem.issuer()) }

/// The member that a plugin names. None if that isn't clear, or if their account can't be used.
pub(super) async fn member(state: &State, person: &Person) -> sqlx::Result<Option<Member>> {
    let given = |text: &Option<String>| text.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
    let (sub, email) = (given(&person.sub), given(&person.email));
    if let Some((sub, issuer)) = sub.as_ref().zip(issuer(state)) {
        let connected: Option<(Uuid, String, bool)> = sqlx::query_as("SELECT id,name,status='active' FROM users WHERE stem_issuer=$1 AND stem_sub=$2")
            .bind(issuer).bind(sub).fetch_optional(&state.db).await?;
        // It is them also if they can't come in. Then nobody else is.
        if let Some((id, name, active)) = connected { return Ok(active.then_some(Member { id, name })); }
    }
    let Some(email) = email else { return Ok(None) };
    let sql = format!("SELECT u.id,u.name FROM users u WHERE lower(u.email)=lower($1) AND u.status='active' AND {KNOWN} AND ($2::text IS NULL OR u.stem_sub IS NULL OR u.stem_sub=$2) LIMIT 2");
    let mut found: Vec<(Uuid, String)> = sqlx::query_as(&sql).bind(email).bind(sub).fetch_all(&state.db).await?;
    // Two could be meant, so nobody is.
    let one = if found.len() == 1 { found.pop() } else { None };
    Ok(one.map(|(id, name)| Member { id, name }))
}

/// Members as events have them, in this order, without those who are gone.
pub(super) async fn persons(state: &State, users: &[Uuid]) -> sqlx::Result<Vec<Person>> {
    let users = &users[..users.len().min(apothecary_link::MAX_PEOPLE)];
    let sql = format!(
        "SELECT CASE WHEN u.stem_issuer=$2 THEN u.stem_sub END,CASE WHEN {KNOWN} THEN u.email END,u.name \
         FROM unnest($1::uuid[]) WITH ORDINALITY AS x(id,n) JOIN users u ON u.id=x.id ORDER BY x.n",
    );
    let rows: Vec<(Option<String>, Option<String>, String)> = sqlx::query_as(&sql).bind(users).bind(issuer(state)).fetch_all(&state.db).await?;
    Ok(rows.into_iter().map(|(sub, email, name)| Person { sub, email, name: Some(name) }).collect())
}
