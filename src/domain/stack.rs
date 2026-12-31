//! Notices of one session share a row, so that a talkative session does not
//! push others out of sight.

use std::collections::HashMap;

use crate::domain::message::{Origin, Session};
use crate::domain::triage::Mail;

/// The most notices one row stands for. They are shown together, and closing
/// the row closes them all, so there are no more than a person can look over.
pub const MOST: usize = 20;

/// Puts `notices`, newest first, into rows. Those in `open` are on screen and
/// stay together as they are: one that arrives meanwhile gets a row of its
/// own, because the person has not seen it. A notice that `is_alone` is not
/// merged either.
pub fn stack<'a>(
    notices: impl Iterator<Item = &'a Mail>,
    open: &[Origin],
    is_alone: impl Fn(&Mail) -> bool,
) -> Vec<Vec<&'a Mail>> {
    let mut rows: Vec<Vec<&Mail>> = Vec::new();
    let mut open_row = None;
    // The row of each session that still takes notices.
    let mut places: HashMap<Session, usize> = HashMap::new();
    for notice in notices {
        let place = if open.contains(notice.origin()) {
            *open_row.get_or_insert_with(|| {
                rows.push(Vec::new());
                rows.len() - 1
            })
        } else {
            let session = notice.message.session();
            match places.get(&session) {
                Some(place) if !is_alone(notice) && rows[*place].len() < MOST => *place,
                _ => {
                    rows.push(Vec::new());
                    if !is_alone(notice) {
                        places.insert(session, rows.len() - 1);
                    }
                    rows.len() - 1
                }
            }
        };
        rows[place].push(notice);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::message::tests::message;

    fn notice(id: i64, session: &str) -> Mail {
        let mut message = message(&format!("{id}"));
        message.id = id;
        message.origin.id = id;
        message.event_kind = crate::domain::message::Event::Result;
        message.reply_session = Some(session.into());
        Mail::new(message)
    }

    fn ids(rows: Vec<Vec<&Mail>>) -> Vec<Vec<i64>> {
        let ids = |row: Vec<&Mail>| row.iter().map(|mail| mail.message.id).collect();
        rows.into_iter().map(ids).collect()
    }

    #[test]
    fn the_notices_of_a_session_share_a_row() {
        let notices = [
            notice(5, "a"),
            notice(4, "b"),
            notice(3, "a"),
            notice(2, "a"),
        ];
        let rows = stack(notices.iter(), &[], |_| false);
        assert_eq!(ids(rows), [vec![5, 3, 2], vec![4]]);
        let rows = stack(notices.iter(), &[], |mail| mail.message.id == 3);
        assert_eq!(ids(rows), [vec![5, 2], vec![4], vec![3]]);
    }

    #[test]
    fn a_notice_that_arrives_does_not_join_what_is_on_screen() {
        let notices = [notice(4, "a"), notice(3, "a"), notice(2, "a")];
        let open = [notices[1].origin().clone(), notices[2].origin().clone()];
        assert_eq!(
            ids(stack(notices.iter(), &open, |_| false)),
            [vec![4], vec![3, 2]]
        );
        // What was opened on its own stays on its own.
        let rows = stack(notices.iter(), &open[..1], |_| false);
        assert_eq!(ids(rows), [vec![4, 2], vec![3]]);
    }

    #[test]
    fn a_row_holds_only_so_many() {
        let notices: Vec<Mail> = (0..45).rev().map(|id| notice(id, "a")).collect();
        let rows = stack(notices.iter(), &[], |_| false);
        let sizes: Vec<usize> = rows.iter().map(Vec::len).collect();
        assert_eq!(sizes, [MOST, MOST, 5]);
    }
}
