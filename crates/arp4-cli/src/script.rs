//! The language of `documents script`: Python, run by the Monty sandbox,
//! with the functions that read and edit one workbook. The script reaches
//! nothing else: the sandbox gives it no file, no network, no process and no
//! module of the host, and it is stopped when it runs longer than
//! [`MOST_SECONDS`] or calls the document more than [`MOST_CALLS`] times.
//!
//! The sandbox pauses at each call of a function of the document; the call's
//! arguments go to the host as JSON and the host's answer is what the call
//! returns. The host, in `main.rs`, reads and edits the document through the
//! same commands a person runs.
use anyhow::Result;
use arp4_cli::data::{Rejection, rejection};
use monty::{MontyRun, RunProgress};
use monty_types::{
    CompileOptions, ExcType, ExtFunctionResult, MontyException, MontyObject, NameLookupResult,
    ObjectRef, PrintWriter, ResourceLimits, ResourceTracker,
};
use serde_json::{Value as Json, json};

/// The seconds a script runs at most, so that one that does not end is
/// stopped.
const MOST_SECONDS: u64 = 60;
/// The calls of the document's functions a script makes at most.
const MOST_CALLS: usize = 200_000;

/// A function of the document: its name, its parameters in order, each with
/// the value it has when left out (none: it must be given), and whether it
/// takes further keyword arguments, passed as `options`.
struct Function {
    name: &'static str,
    parameters: &'static [(&'static str, Option<Default>)],
    options: bool,
}

#[derive(Clone, Copy)]
enum Default {
    None,
    False,
}

const FUNCTIONS: [Function; 7] = [
    Function {
        name: "sheets",
        parameters: &[],
        options: false,
    },
    Function {
        name: "cells",
        parameters: &[("sheet", None)],
        options: false,
    },
    Function {
        name: "table",
        parameters: &[("sheet", None), ("header", Some(Default::None))],
        options: false,
    },
    Function {
        name: "date",
        parameters: &[("value", None)],
        options: false,
    },
    Function {
        name: "write",
        parameters: &[
            ("sheet", None),
            ("cell", None),
            ("value", None),
            ("formula", Some(Default::False)),
        ],
        options: false,
    },
    Function {
        name: "update",
        parameters: &[
            ("record", None),
            ("values", None),
            ("formula", Some(Default::False)),
        ],
        options: false,
    },
    Function {
        name: "run",
        parameters: &[("command", None)],
        options: true,
    },
];

impl Function {
    /// How the function is called, for a call that does not fit.
    fn signature(&self) -> String {
        let mut parts: Vec<String> = self
            .parameters
            .iter()
            .map(|(name, default)| match default {
                None => (*name).to_owned(),
                Some(Default::None) => format!("{name}=None"),
                Some(Default::False) => format!("{name}=False"),
            })
            .collect();
        if self.options {
            parts.push("**options".into());
        }
        format!("{}({})", self.name, parts.join(", "))
    }

    /// The arguments of a call as a mapping of the parameters.
    fn bound(&self, call: &monty::FunctionCall) -> Result<Json, String> {
        let misfit = |what: String| format!("{what}; it is called as {}", self.signature());
        let mut given = serde_json::Map::new();
        let mut options = serde_json::Map::new();
        if call.args.args().len() > self.parameters.len() {
            return Err(misfit(format!(
                "{} takes at most {} positional arguments",
                self.name,
                self.parameters.len()
            )));
        }
        for ((name, _), value) in self.parameters.iter().zip(call.args.args()) {
            given.insert((*name).to_owned(), to_json(value)?);
        }
        for (key, value) in call.args.kwargs() {
            let key = key.as_str().unwrap_or_default();
            if self.parameters.iter().any(|(name, _)| *name == key) {
                if given.insert(key.to_owned(), to_json(value)?).is_some() {
                    return Err(misfit(format!("{} is given {key} twice", self.name)));
                }
            } else if self.options {
                options.insert(key.to_owned(), to_json(value)?);
            } else {
                return Err(misfit(format!("{} takes no {key}", self.name)));
            }
        }
        for (name, default) in self.parameters {
            if given.contains_key(*name) {
                continue;
            }
            match default {
                None => return Err(misfit(format!("{} needs {name}", self.name))),
                Some(Default::None) => given.insert((*name).to_owned(), Json::Null),
                Some(Default::False) => given.insert((*name).to_owned(), json!(false)),
            };
        }
        if self.options {
            given.insert("options".into(), Json::Object(options));
        }
        Ok(Json::Object(given))
    }
}

/// A value of the script as JSON: what a cell holds or an option takes.
fn to_json(value: ObjectRef<'_>) -> Result<Json, String> {
    if value.type_name() == "NoneType" {
        return Ok(Json::Null);
    }
    if let Some(flag) = value.as_bool() {
        return Ok(json!(flag));
    }
    if let Some(number) = value.as_int() {
        return Ok(json!(number));
    }
    if let Some(number) = value.as_float() {
        // A cell holds fifteen significant digits, as Excel keeps them: the
        // noise of binary arithmetic past them (530 * 1.1 is
        // 583.0000000000001) is not written.
        let number = format!("{number:.14e}").parse::<f64>().unwrap_or(number);
        // A whole number computed as a float is written as the integer the
        // cell holds: 1500.0 is 1500.
        if number.fract() == 0.0 && number.abs() < 9.0e15 {
            return Ok(json!(number as i64));
        }
        return serde_json::Number::from_f64(number)
            .map(Json::Number)
            .ok_or_else(|| format!("{number} is no number a cell holds"));
    }
    if let Some(text) = value.as_str() {
        return Ok(json!(text));
    }
    if let Some(pairs) = value.pairs() {
        let mut members = serde_json::Map::new();
        for (key, value) in pairs {
            let Some(key) = key.as_str() else {
                return Err(format!(
                    "a key of a dict given to the document is a str, not {}",
                    key.type_name()
                ));
            };
            members.insert(key.to_owned(), to_json(value)?);
        }
        return Ok(Json::Object(members));
    }
    if let Some(items) = value.items() {
        return items
            .into_iter()
            .map(to_json)
            .collect::<Result<Vec<_>, _>>()
            .map(Json::Array);
    }
    Err(format!(
        "a {} is not given to the document; give a str, an int, a float, a bool, None, a list or a dict",
        value.type_name()
    ))
}

/// What the host answers, as a value of the script.
fn from_json(value: &Json) -> MontyObject {
    match value {
        Json::Null => MontyObject::none(),
        Json::Bool(flag) => MontyObject::bool(*flag),
        Json::Number(number) => number.as_i64().map_or_else(
            || MontyObject::float(number.as_f64().unwrap_or(f64::NAN)),
            MontyObject::int,
        ),
        Json::String(text) => MontyObject::string(text.clone()),
        Json::Array(items) => MontyObject::list(items.iter().map(from_json)),
        Json::Object(members) => MontyObject::dict(
            members
                .iter()
                .map(|(key, value)| (MontyObject::string(key.clone()), from_json(value))),
        ),
    }
}

/// Evaluates the script `source`, read from `name`, giving it `arguments` as
/// `args` and the functions `host` serves by name. Returns what it printed.
/// A script that fails is refused as `script_failed`, with the line it failed
/// at and, when a function of the document was refused, that refusal.
pub fn evaluate(
    name: &str,
    source: &str,
    arguments: &Json,
    host: &mut dyn FnMut(&str, Json) -> Result<Json>,
) -> Result<String> {
    let failed = |error: &MontyException, refused: Option<Json>| {
        let line = error
            .traceback()
            .iter()
            .rev()
            .find(|frame| frame.filename == name)
            .map(|frame| frame.start.line);
        let mut message = format!(
            "the script failed, so nothing is recorded: {}",
            error.summary()
        );
        if message.ends_with("found `from`") {
            message.push_str("; from is a word of Python: give run the option --from as from_");
        }
        let mut payload =
            json!({"code":"script_failed","message":message,"traceback":error.to_string()});
        if let Some(line) = line {
            payload["line"] = json!(line);
        }
        if let Some(refused) = refused {
            payload["error"] = refused;
        }
        anyhow::Error::new(Rejection(payload))
    };
    let mut inputs = vec!["args".to_owned()];
    inputs.extend(FUNCTIONS.iter().map(|function| function.name.to_owned()));
    let runner = MontyRun::new(source.to_owned(), name, inputs, CompileOptions::default())
        .map_err(|error| failed(&error, None))?;
    let mut values = vec![from_json(arguments)];
    values.extend(
        FUNCTIONS
            .iter()
            .map(|function| MontyObject::function(function.name.to_owned(), None)),
    );
    let limits = ResourceLimits {
        max_feed_duration: Some(std::time::Duration::from_secs(MOST_SECONDS)),
        ..ResourceLimits::default()
    };
    let mut printed = String::new();
    // The refusal of the document the script was last given.
    let mut refused: Option<(String, Json)> = None;
    let mut calls = 0usize;
    let mut progress = runner.start(
        values,
        ResourceTracker::new(limits),
        PrintWriter::CollectString(&mut printed, None),
    );
    loop {
        let call = match progress {
            Ok(RunProgress::Complete(_)) => return Ok(printed),
            Ok(RunProgress::FunctionCall(call)) => call,
            // The sandbox asks for a name the script does not define: there
            // is none, which fails the script at its line as Python does.
            Ok(RunProgress::NameLookup(lookup)) => {
                progress = lookup.resume(
                    NameLookupResult::Undefined,
                    PrintWriter::CollectString(&mut printed, None),
                );
                continue;
            }
            Ok(_) => {
                return Err(Rejection(json!({"code":"script_failed","message":"the script waits for something a script of a document does not have: it imports no module of the host, opens no file and awaits nothing"})).into());
            }
            Err(error) => {
                let refused = refused
                    .filter(|(message, _)| error.message().is_some_and(|told| told == message))
                    .map(|(_, refused)| refused);
                return Err(failed(&error, refused));
            }
        };
        calls += 1;
        let answer = if calls > MOST_CALLS {
            Err(format!(
                "the script called the document more than {MOST_CALLS} times"
            ))
        } else {
            match FUNCTIONS
                .iter()
                .find(|function| function.name == call.function_name)
            {
                None => Err(format!(
                    "the document has no function {}",
                    call.function_name
                )),
                Some(function) => function.bound(&call).and_then(|given| {
                    host(function.name, given).map_err(|error| match rejection(&error) {
                        Some(payload) => {
                            let message = format!(
                                "{}: {}",
                                function.name,
                                payload["message"]
                                    .as_str()
                                    .map_or_else(|| payload.to_string(), str::to_owned)
                            );
                            refused = Some((message.clone(), payload.clone()));
                            message
                        }
                        None => format!("{}: {error:#}", function.name),
                    })
                }),
            }
        };
        let result = match answer {
            Ok(answer) => ExtFunctionResult::Return(from_json(&answer)),
            Err(message) => {
                ExtFunctionResult::Error(MontyException::new(ExcType::ValueError, Some(message)))
            }
        };
        progress = call.resume(result, PrintWriter::CollectString(&mut printed, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `source` prints and the calls it makes of the document, each
    /// answered with `answer`.
    fn run(source: &str, answer: Json) -> (Result<String>, Vec<(String, Json)>) {
        let mut calls = vec![];
        let result = evaluate(
            "edit.py",
            source,
            &json!({"month":"4月","rows":[1, 2.5, null, true]}),
            &mut |name, given| {
                calls.push((name.to_owned(), given));
                Ok(answer.clone())
            },
        );
        (result, calls)
    }

    fn printed(source: &str, answer: Json) -> String {
        run(source, answer).0.unwrap()
    }

    /// What the document is given by the one call `source` makes.
    fn given(source: &str) -> Json {
        let (result, mut calls) = run(source, Json::Null);
        result.unwrap();
        assert_eq!(calls.len(), 1, "{source}");
        calls.remove(0).1
    }

    fn refusal(result: Result<String>) -> Json {
        rejection(&result.unwrap_err()).unwrap().clone()
    }

    #[test]
    fn a_script_reads_its_arguments_and_the_answers() {
        assert_eq!(
            printed("print(args['month'], args['rows'])", Json::Null),
            "4月 [1, 2.5, None, True]\n"
        );
        let sheets = json!([{"name":"一覧","rows":3}]);
        assert_eq!(
            printed(
                "for s in sheets():\n    print(s['name'], s['rows'])",
                sheets
            ),
            "一覧 3\n"
        );
    }

    #[test]
    fn arguments_are_bound_by_place_and_by_name() {
        assert_eq!(
            given("write('S', 'A1', 5)"),
            json!({"sheet":"S","cell":"A1","value":5,"formula":false})
        );
        assert_eq!(
            given("write('S', value='=A1', cell='B1', formula=True)"),
            json!({"sheet":"S","cell":"B1","value":"=A1","formula":true})
        );
        assert_eq!(given("table('S')"), json!({"sheet":"S","header":null}));
        assert_eq!(
            given("run('rows insert', sheet='S', count=2)"),
            json!({"command":"rows insert","options":{"sheet":"S","count":2}})
        );
    }

    #[test]
    fn a_call_that_does_not_fit_says_how_it_is_called() {
        for (source, told) in [
            (
                "write('S', 'A1')",
                "write needs value; it is called as write(sheet, cell, value, formula=False)",
            ),
            ("sheets('S')", "sheets takes at most 0 positional arguments"),
            ("cells('S', sheet='T')", "cells is given sheet twice"),
            (
                "table('S', rows=1)",
                "table takes no rows; it is called as table(sheet, header=None)",
            ),
            (
                "run()",
                "run needs command; it is called as run(command, **options)",
            ),
        ] {
            let (result, calls) = run(source, Json::Null);
            assert!(calls.is_empty(), "{source}");
            let refusal = refusal(result);
            assert_eq!(refusal["code"], "script_failed", "{source}");
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains(told), "{told}: {message}");
        }
    }

    /// Numbers are given as a cell holds them: fifteen digits, and a whole
    /// number as an integer.
    #[test]
    fn values_are_given_as_a_cell_holds_them() {
        let value = |written: &str| given(&format!("write('S', 'A1', {written})"))["value"].clone();
        assert_eq!(value("530 * 1.1"), json!(583));
        assert_eq!(value("0.1 + 0.2"), json!(0.3));
        assert_eq!(value("3000 / 2").to_string(), "1500");
        assert_eq!(value("1e20"), json!(1e20));
        assert_eq!(value("None"), Json::Null);
        assert_eq!(value("True"), json!(true));
        assert_eq!(value("{'a': [1, '二']}"), json!({"a":[1,"二"]}));
        for (written, told) in [
            ("float('nan')", "no number a cell holds"),
            ("{1: 2}", "a key of a dict"),
            ("sheets", "is not given to the document"),
        ] {
            let (result, _) = run(&format!("write('S', 'A1', {written})"), Json::Null);
            let refusal = refusal(result);
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains(told), "{told}: {message}");
        }
    }

    #[test]
    fn a_failing_script_names_its_line() {
        let (result, _) = run("x = 1\ny = x + missing\n", Json::Null);
        let failed = refusal(result);
        assert_eq!(failed["code"], "script_failed");
        assert_eq!(failed["line"], 2);
        let message = failed["message"].as_str().unwrap();
        assert!(
            message.contains("name 'missing' is not defined"),
            "{message}"
        );
        assert!(failed.get("error").is_none());
        // It is an exception as any other.
        let handled = "try:\n    missing\nexcept NameError:\n    print('none')\n";
        assert_eq!(printed(handled, Json::Null), "none\n");
        let (result, _) = run("if:\n", Json::Null);
        assert_eq!(refusal(result)["code"], "script_failed");
        let (result, _) = run("run('rows delete', sheet='S', from=5)", Json::Null);
        let message = refusal(result)["message"].to_string();
        assert!(message.ends_with("as from_\""), "{message}");
    }

    /// A refusal of the document fails the script with it, unless the script
    /// handles it; one handled is not told of a later failure.
    #[test]
    fn a_refusal_of_the_document_is_told_with_the_failure() {
        let evaluated = |source: &str| {
            evaluate("edit.py", source, &json!({}), &mut |_, _| {
                Err(Rejection(json!({"code":"sheet_not_found","message":"no sheet X"})).into())
            })
        };
        let failed = refusal(evaluated("\ncells('X')"));
        assert_eq!(failed["error"]["code"], "sheet_not_found");
        assert_eq!(failed["line"], 2);
        assert!(
            failed["message"]
                .as_str()
                .unwrap()
                .contains("cells: no sheet X")
        );
        let handled = "try:\n    cells('X')\nexcept ValueError as e:\n    print(e)\n";
        assert_eq!(evaluated(handled).unwrap(), "cells: no sheet X\n");
        let later = refusal(evaluated(&format!("{handled}raise ValueError('other')\n")));
        assert!(later.get("error").is_none(), "{later}");
        // An error that is no refusal is told by its message alone.
        let plain = evaluate("edit.py", "sheets()", &json!({}), &mut |_, _| {
            anyhow::bail!("disk full")
        });
        let plain = refusal(plain);
        assert!(
            plain["message"]
                .as_str()
                .unwrap()
                .contains("sheets: disk full")
        );
        assert!(plain.get("error").is_none());
    }

    #[test]
    fn a_script_reaches_neither_files_nor_modules_of_the_host() {
        for source in [
            "open('C:/Windows/win.ini').read()",
            "import subprocess\nsubprocess.run(['cmd'])",
            "import socket\nsocket.socket()",
            "import os\nprint(os.environ['PATH'])",
            "__import__('os').system('dir')",
        ] {
            let (result, calls) = run(source, Json::Null);
            assert_eq!(refusal(result)["code"], "script_failed", "{source}");
            assert!(calls.is_empty());
        }
    }
}
