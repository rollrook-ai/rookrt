use crate::dataflow::{
    AnswerRecord, CommandRecord, Context, DataFlow, FlowError, Point, Sequenced, ToldRecord,
};
use crate::event::{Event, EventBody, Input};
use crate::state::RunStatus;
use runa_bin::Constant;
use serde::{Deserialize, Serialize};

/// How two runs' data flow differs: where they part, what each told the agent and was answered
/// after that, the variables that end up different, and how long each took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunDiff {
    /// The first run.
    pub run_a: String,
    /// The second run.
    pub run_b: String,
    /// The first run's program's entry file, as the runa-bin's `sources` name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// How many events the two have in common before they part.
    pub common_events: usize,
    /// Where they part; `None` when one run's events are all the other's.
    pub divergence: Option<Divergence>,
    /// What each told the agent after they parted.
    pub told: Sides<Vec<ToldRecord>>,
    /// The answers each was given after they parted.
    pub answers: Sides<Vec<AnswerRecord>>,
    /// The commands each ran after they parted.
    pub commands: Sides<Vec<CommandRecord>>,
    /// The variables that differ at the end of each, frame by frame.
    #[serde(rename = "variables")]
    pub list_variables: Vec<VariableDiff>,
    /// Where each stands.
    pub status: Sides<RunStatus>,
    /// How long each ran after they parted, from the first event that differs to its last, in
    /// milliseconds.
    pub time_ms: Sides<u64>,
    /// How long each ran in all, from its earliest event to its latest, in milliseconds; a fork's
    /// counts its parent's time up to the fork.
    pub total_ms: Sides<u64>,
    /// The tokens each used, when its harness said.
    pub tokens: Sides<Option<u64>>,
}

/// A value for each of two runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sides<T> {
    /// The first run's.
    pub a: T,
    /// The second run's.
    pub b: T,
}

/// Where two runs part: the first event that differs, or that one has and the other does not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Divergence {
    /// The first run's event there.
    pub a: Option<Event>,
    /// The second run's event there.
    pub b: Option<Event>,
}

/// A variable that differs between two runs at their ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariableDiff {
    /// The thread.
    pub thread: usize,
    /// The frame's place in its thread's stack, from the bottom.
    pub depth: usize,
    /// The frame's function, by name, in the first run, or the second where the first has none.
    pub function: String,
    /// The variable.
    pub name: String,
    /// Its value in the first run.
    pub a: Option<Constant>,
    /// Its value in the second.
    pub b: Option<Constant>,
}

impl RunDiff {
    /// Compare two runs' data flow. Events are compared by what they record and where, not by their
    /// numbers or times; a run's start is not compared, as a fork's names its parent, and what was
    /// told the agent is compared by its kind and the program's text, not by the instructions around
    /// it, which name each run's own session.
    ///
    /// # Errors
    ///
    /// [`FlowError::Replay`] when either log does not replay.
    pub fn between(flow_a: &DataFlow, flow_b: &DataFlow) -> Result<RunDiff, FlowError> {
        let list_a = RunDiff::comparable(flow_a.list_events);
        let list_b = RunDiff::comparable(flow_b.list_events);
        let common_events = list_a
            .iter()
            .zip(&list_b)
            .take_while(|(event_a, event_b)| RunDiff::is_same(event_a, event_b))
            .count();
        let divergence = if common_events == list_a.len() && common_events == list_b.len() {
            None
        } else {
            Some(Divergence {
                a: list_a.get(common_events).map(|event| (*event).clone()),
                b: list_b.get(common_events).map(|event| (*event).clone()),
            })
        };
        let parted_a = RunDiff::parted_at(&list_a, common_events);
        let parted_b = RunDiff::parted_at(&list_b, common_events);
        let end_a = flow_a.context_at(Point::End)?;
        let end_b = flow_b.context_at(Point::End)?;
        Ok(RunDiff {
            run_a: end_a.run_id.clone(),
            run_b: end_b.run_id.clone(),
            entry: end_a.entry.clone(),
            common_events,
            divergence,
            told: Sides {
                a: RunDiff::after(&end_a.list_told, parted_a),
                b: RunDiff::after(&end_b.list_told, parted_b),
            },
            answers: Sides {
                a: RunDiff::after(&end_a.list_answers, parted_a),
                b: RunDiff::after(&end_b.list_answers, parted_b),
            },
            commands: Sides {
                a: RunDiff::after(&end_a.list_commands, parted_a),
                b: RunDiff::after(&end_b.list_commands, parted_b),
            },
            list_variables: RunDiff::variables(&end_a, &end_b),
            status: Sides {
                a: end_a.status.clone(),
                b: end_b.status.clone(),
            },
            time_ms: Sides {
                a: RunDiff::time_after(&list_a, common_events),
                b: RunDiff::time_after(&list_b, common_events),
            },
            total_ms: Sides {
                a: RunDiff::duration(flow_a.list_events),
                b: RunDiff::duration(flow_b.list_events),
            },
            tokens: Sides {
                a: RunDiff::tokens(flow_a.list_events),
                b: RunDiff::tokens(flow_b.list_events),
            },
        })
    }

    fn comparable(list_events: &[Event]) -> Vec<&Event> {
        list_events
            .iter()
            .filter(|event| !matches!(event.input(), Some(Input::Start { .. })))
            .collect()
    }

    fn is_same(event_a: &Event, event_b: &Event) -> bool {
        let is_same_body = match (&event_a.body, &event_b.body) {
            (
                EventBody::Told {
                    what: what_a,
                    text: text_a,
                    ..
                },
                EventBody::Told {
                    what: what_b,
                    text: text_b,
                    ..
                },
            ) => what_a == what_b && text_a == text_b,
            (body_a, body_b) => body_a == body_b,
        };
        event_a.thread == event_b.thread && event_a.location == event_b.location && is_same_body
    }

    fn parted_at(list_events: &[&Event], common_events: usize) -> u64 {
        list_events
            .get(common_events)
            .map_or(u64::MAX, |event| event.seq)
    }

    fn after<T: Clone + Sequenced>(list_records: &[T], parted: u64) -> Vec<T> {
        list_records
            .iter()
            .filter(|record| record.seq() >= parted)
            .cloned()
            .collect()
    }

    fn variables(end_a: &Context, end_b: &Context) -> Vec<VariableDiff> {
        let mut list_diffs = Vec::new();
        let thread_count = end_a.list_threads.len().max(end_b.list_threads.len());
        for thread in 0..thread_count {
            let list_frames_a = end_a
                .list_threads
                .get(thread)
                .map(|view| view.list_frames.as_slice())
                .unwrap_or_default();
            let list_frames_b = end_b
                .list_threads
                .get(thread)
                .map(|view| view.list_frames.as_slice())
                .unwrap_or_default();
            for depth in 0..list_frames_a.len().max(list_frames_b.len()) {
                let frame_a = list_frames_a.get(depth);
                let frame_b = list_frames_b.get(depth);
                let function = frame_a
                    .or(frame_b)
                    .map(|frame| frame.name.clone())
                    .unwrap_or_default();
                let mut list_names: Vec<&String> = frame_a
                    .into_iter()
                    .chain(frame_b)
                    .flat_map(|frame| frame.map_variables.keys())
                    .collect();
                list_names.sort();
                list_names.dedup();
                for name in list_names {
                    let value_a = frame_a
                        .and_then(|frame| frame.map_variables.get(name))
                        .cloned();
                    let value_b = frame_b
                        .and_then(|frame| frame.map_variables.get(name))
                        .cloned();
                    if value_a != value_b {
                        list_diffs.push(VariableDiff {
                            thread,
                            depth,
                            function: function.clone(),
                            name: name.clone(),
                            a: value_a,
                            b: value_b,
                        });
                    }
                }
            }
        }
        list_diffs
    }

    fn duration(list_events: &[Event]) -> u64 {
        let earliest = list_events.iter().map(|event| event.at_ms).min();
        let latest = list_events.iter().map(|event| event.at_ms).max();
        match (earliest, latest) {
            (Some(earliest), Some(latest)) => latest - earliest,
            _ => 0,
        }
    }

    fn time_after(list_events: &[&Event], common_events: usize) -> u64 {
        match (list_events.get(common_events), list_events.last()) {
            (Some(parted), Some(last)) => last.at_ms.saturating_sub(parted.at_ms),
            _ => 0,
        }
    }

    fn tokens(list_events: &[Event]) -> Option<u64> {
        list_events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::Input {
                    input: Input::TurnEnded { tokens },
                } => *tokens,
                _ => None,
            })
            .reduce(|total, tokens| total + tokens)
    }
}
