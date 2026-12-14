extern crate dprint_development;
extern crate dprint_plugin_biome;

use std::path::PathBuf;
use std::sync::Arc;

use dprint_core::configuration::*;
use dprint_development::*;
use dprint_plugin_biome::configuration::Configuration;
use dprint_plugin_biome::configuration::resolve_config;
use dprint_plugin_biome::*;
use pretty_assertions::assert_eq;

#[test]
fn test_specs() {
  let global_config = GlobalConfiguration::default();

  run_specs(
    &PathBuf::from("./tests/specs"),
    &ParseSpecOptions {
      default_file_name: "file.ts",
    },
    &RunSpecsOptions {
      fix_failures: false,
      format_twice: true,
    },
    {
      let global_config = global_config.clone();
      Arc::new(move |file_path, file_text, range, spec_config| {
        let spec_config: ConfigKeyMap = serde_json::from_value(spec_config.clone().into()).unwrap();
        let config_result = resolve_config(spec_config, &global_config);
        ensure_no_diagnostics(&config_result.diagnostics);

        let result = match range {
          Some(range) => format_text_range(file_path, file_text, range, &config_result.config),
          None => format_text(file_path, file_text, &config_result.config),
        };
        Ok(result?)
      })
    },
    Arc::new(move |_file_path, _file_text, _spec_config| panic!("Plugin does not support dprint-core tracing.")),
  )
}

#[test]
fn should_fail_on_parse_error_js() {
  let config = Configuration::default();
  let err = format_text(&PathBuf::from("./file.ts"), "const t string = 5;", &config).unwrap_err();
  assert_eq!(
    err.to_string(),
    r#"parse ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

  × Const declarations must have an initialized value.
    at line 1, column 7
  
  i This variable needs to be initialized.
  


parse ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

  × Expected a semicolon or an implicit semicolon after a statement, but found none
    at line 1, column 9
  
  i An explicit or implicit semicolon is expected here...
  
  i ...Which is required to end this statement
  

"#
  );
}

#[test]
fn should_show_where_parse_errors_are() {
  let config = Configuration {
    css_enabled: Some(true),
    graphql_enabled: Some(true),
    ..Default::default()
  };
  for (file_name, text, expected) in [
    (
      "file.ts",
      "let a = 1;\n\nconst t string = 5;\n",
      "  × Const declarations must have an initialized value.\n    at line 3, column 7\n",
    ),
    // the column counts characters, and a `\r\n` is one line break
    (
      "file.ts",
      "é\r\n  let t string = 5;\r\n",
      "  × Expected a semicolon or an implicit semicolon after a statement, but found none\n    at line 2, column 9\n",
    ),
    // so is a `\r` on its own
    (
      "file.ts",
      "a;\rconst t string = 5;",
      "  × Const declarations must have an initialized value.\n    at line 2, column 7\n",
    ),
    (
      "file.json",
      "{\n  \"a\": 1,\n  \"b\"\n}\n",
      "  × expected `:` but instead found `}`\n    at line 4, column 1\n",
    ),
    (
      "file.css",
      "a {\n  color: red;\n\n.b {\n  margin: 0\n}\n@media {\n",
      "  × expected `}` but instead the file ends\n    at line 8, column 1\n",
    ),
    (
      "file.graphql",
      "query {\n  a {\n    b(\n  }\n}\n",
      "    at line 4, column 3\n",
    ),
  ] {
    let err = format_text(&PathBuf::from(file_name), text, &config).unwrap_err();
    let err_str = err.to_string();
    assert!(err_str.contains(expected), "{text:?}: {err_str}");
  }
}

#[test]
fn should_show_where_a_parse_error_without_a_message_is() {
  // Biome's lexer reports a backslash at the end of the file with an empty message
  let err = format_text(
    &PathBuf::from("./file.ts"),
    "let a = \"abc\\",
    &Configuration::default(),
  )
  .unwrap_err();
  let err_str = err.to_string();
  assert!(err_str.contains("\n  × at line 1, column 13\n"), "{err_str}");
}

#[test]
fn should_not_crash_on_parse_error_spans() {
  // Biome's code frames panic on spans like these, which would stop the whole dprint run, so
  // the plugin doesn't show them
  let config = Configuration {
    css_enabled: Some(true),
    graphql_enabled: Some(true),
    ..Default::default()
  };
  let long = "x".repeat(450);
  for (file_name, text, message) in [
    // the span is the line break after the number, and the next line is indented
    (
      "file.json",
      "{\n  \"version\": 1.\n  \"name\": \"x\"\n}".to_string(),
      "Missing fraction",
    ),
    (
      "file.json",
      "{\n  \"a\": 1e\n  \"b\": 2\n}".to_string(),
      "Missing exponent",
    ),
    // the span ends inside the no-break space
    ("file.json", "[1e\u{a0}]".to_string(), "Missing exponent"),
    // the span starts inside the byte order mark
    ("file.ts", "\u{feff}#{`.".to_string(), "expected `!` following a `#`"),
    // a line wider than 400 columns, whose span ends or starts on the `\n` of a `\r\n`
    ("file.json", format!("[\"{long}\", 1.\r\n2]"), "Missing fraction"),
    (
      "file.graphql",
      format!("query {{ a(b: \"{long}\") }} \\\r\n"),
      "at line 1,",
    ),
    ("file.css", format!("a {{ b: \"{long}\"; }} \\\r\n"), "at line 1,"),
    (
      "file.ts",
      format!("let a = \"{long}\"; \\\r\n"),
      "at line 1, column 463",
    ),
    // a line wider than 400 columns that starts with characters of no width
    (
      "file.ts",
      format!("\u{0}\u{0}let a = \"{long}\";"),
      "at line 1, column 2",
    ),
    (
      "file.css",
      format!("\u{0}\u{0}a {{ b: \"{long}\" }}"),
      "at line 1, column 2",
    ),
    (
      "file.graphql",
      format!("\u{0}\u{0}query {{ a(b: \"{long}\") }}"),
      "at line 1, column 2",
    ),
    ("file.json", format!("[1.\n\u{301}\"{long}\"]"), "at line 2, column 1"),
  ] {
    let result = std::panic::catch_unwind(|| format_text(&PathBuf::from(file_name), &text, &config));
    let err = result.unwrap_or_else(|_| panic!("panicked on {text:?}")).unwrap_err();
    assert!(err.to_string().contains(message), "{text:?}: {err}");
  }
}

#[test]
fn should_show_up_to_20_parse_errors() {
  let config = Configuration::default();
  // almost every token of this is a parse error
  let text = "@@ ) ] } ;; %%\n".repeat(100);
  let err = format_text(&PathBuf::from("./file.ts"), &text, &config).unwrap_err();
  let err_str = err.to_string();
  assert_eq!(err_str.matches("parse ━").count(), 20);
  let options = biome_js_parser::JsParserOptions {
    parse_class_parameter_decorators: true,
  };
  let diagnostics = biome_js_parser::parse(&text, biome_languages::JsFileSource::ts(), options).into_diagnostics();
  let expected_end = format!("\nDiagnostics not shown: {}.", diagnostics.len() - 20);
  assert!(err_str.ends_with(&expected_end), "{expected_end:?}");
}

#[test]
fn should_fail_on_parse_error_json() {
  let config = Configuration::default();
  let err = format_text(&PathBuf::from("./file.json"), "{", &config).unwrap_err();
  let err_str = err.to_string();
  assert!(
    err_str.contains("expected `}` but instead the file ends"),
    "Unexpected error: {}",
    err_str
  );
}

#[test]
fn should_not_format_disabled_languages() {
  let mut config_map = ConfigKeyMap::new();
  for key in ["typescript.enabled", "jsonc.enabled"] {
    config_map.insert(key.to_string(), ConfigKeyValue::from_bool(false));
  }
  let result = resolve_config(config_map, &GlobalConfiguration::default());
  assert!(result.diagnostics.is_empty());
  for (file_name, text, expected) in [
    ("file.ts", "a", None),
    ("file.tsx", "a", None),
    ("file.mts", "a", None),
    ("file.jsonc", "[1,2]", None),
    ("file.js", "a", Some("a;\n")),
    ("file.jsx", "a", Some("a;\n")),
    ("file.json", "[1,2]", Some("[1, 2]\n")),
  ] {
    let output = format_text(&PathBuf::from(file_name), text, &result.config).unwrap();
    assert_eq!(output.as_deref(), expected, "{file_name}");
  }

  let mut config_map = ConfigKeyMap::new();
  for key in ["javascript.enabled", "json.enabled"] {
    config_map.insert(key.to_string(), ConfigKeyValue::from_bool(false));
  }
  let result = resolve_config(config_map, &GlobalConfiguration::default());
  assert!(result.diagnostics.is_empty());
  for (file_name, text, expected) in [
    ("file.js", "a", None),
    ("file.cjs", "a", None),
    ("file.json", "[1,2]", None),
    ("file.ts", "a", Some("a;\n")),
    ("file.jsonc", "[1,2]", Some("[1, 2]\n")),
  ] {
    let output = format_text(&PathBuf::from(file_name), text, &result.config).unwrap();
    assert_eq!(output.as_deref(), expected, "{file_name}");
  }
}

#[test]
fn language_enabled_defaults() {
  use dprint_plugin_biome::configuration::Language;

  let config = Configuration::default();
  let enabled = Language::ALL
    .into_iter()
    .filter(|language| config.is_language_enabled(*language))
    .collect::<Vec<_>>();
  assert_eq!(
    enabled,
    vec![
      Language::TypeScript,
      Language::JavaScript,
      Language::Json,
      Language::Jsonc
    ]
  );
  let config = Configuration {
    css_enabled: Some(true),
    graphql_enabled: Some(true),
    ..Default::default()
  };
  assert!(
    Language::ALL
      .into_iter()
      .all(|language| config.is_language_enabled(language))
  );
  for language in Language::ALL {
    for ext in language.extensions() {
      assert_eq!(Language::from_extension(ext), Some(language), "{ext}");
    }
  }
}

#[test]
fn formats_all_graphql_extensions() {
  let config = Configuration {
    graphql_enabled: Some(true),
    ..Default::default()
  };
  for file_name in ["file.graphql", "file.graphqls", "file.gql", "file.GQL"] {
    let output = format_text(&PathBuf::from(file_name), "query{a}", &config).unwrap();
    assert_eq!(output.as_deref(), Some("query {\n\ta\n}\n"), "{file_name}");
  }
}

#[test]
fn expands_package_json_files_only() {
  let config = Configuration::default();
  let text = "{ \"files\": [\"dist\"] }\n";
  for file_name in ["package.json", "dir/package.json", "Package.JSON"] {
    let output = format_text(&PathBuf::from(file_name), text, &config).unwrap();
    assert_eq!(
      output.as_deref(),
      Some("{\n\t\"files\": [\n\t\t\"dist\"\n\t]\n}\n"),
      "{file_name}"
    );
  }
  for file_name in ["file.json", "package.jsonc", "my-package.json"] {
    // already formatted with `auto`
    let output = format_text(&PathBuf::from(file_name), text, &config).unwrap();
    assert_eq!(output, None, "{file_name}");
  }
}

#[test]
fn new_line_kind_auto_keeps_file_line_endings() {
  let global_config = GlobalConfiguration {
    new_line_kind: Some(NewLineKind::Auto),
    ..Default::default()
  };
  let mut config_map = ConfigKeyMap::new();
  for key in ["css.enabled", "graphql.enabled"] {
    config_map.insert(key.to_string(), ConfigKeyValue::from_bool(true));
  }
  let result = resolve_config(config_map, &global_config);
  assert!(result.diagnostics.is_empty());
  for (file_name, crlf_text, expected_crlf) in [
    ("file.ts", "a  ;\r\nb  ;\r\n", "a;\r\nb;\r\n"),
    ("file.json", "[1,\r\n2]\r\n", "[1, 2]\r\n"),
    ("file.css", "a{color:red}\r\n", "a {\r\n\tcolor: red;\r\n}\r\n"),
    ("file.graphql", "query{a}\r\n", "query {\r\n\ta\r\n}\r\n"),
  ] {
    let output = format_text(&PathBuf::from(file_name), crlf_text, &result.config).unwrap();
    assert_eq!(output.as_deref(), Some(expected_crlf), "{file_name}");
    let lf_text = crlf_text.replace("\r\n", "\n");
    let output = format_text(&PathBuf::from(file_name), &lf_text, &result.config).unwrap();
    assert_eq!(output, Some(expected_crlf.replace("\r\n", "\n")), "{file_name}");
  }

  // the plugin's own option accepts it too
  let mut config_map = ConfigKeyMap::new();
  config_map.insert("lineEnding".to_string(), ConfigKeyValue::from_str("auto"));
  let result = resolve_config(config_map, &GlobalConfiguration::default());
  assert!(result.diagnostics.is_empty());
  let output = format_text(&PathBuf::from("file.ts"), "a  ;\r\n", &result.config).unwrap();
  assert_eq!(output.as_deref(), Some("a;\r\n"));
}

#[test]
fn unsupported_line_width_is_a_config_diagnostic() {
  let global_config = GlobalConfiguration {
    line_width: Some(400),
    ..Default::default()
  };
  let result = resolve_config(ConfigKeyMap::new(), &global_config);
  assert_eq!(get_diagnostic_property_names(&result.diagnostics), vec!["lineWidth"]);

  // a supported value in the plugin config is used instead
  let mut config_map = ConfigKeyMap::new();
  config_map.insert("lineWidth".to_string(), ConfigKeyValue::from_i32(120));
  let result = resolve_config(config_map, &global_config);
  assert!(result.diagnostics.is_empty());
  assert_eq!(result.config.javascript_line_width, Some(120));

  // as long as every language has one
  let mut config_map = ConfigKeyMap::new();
  for key in ["javascript.lineWidth", "json.lineWidth", "css.lineWidth"] {
    config_map.insert(key.to_string(), ConfigKeyValue::from_i32(120));
  }
  let result = resolve_config(config_map, &global_config);
  assert_eq!(get_diagnostic_property_names(&result.diagnostics), vec!["lineWidth"]);

  let mut config_map = ConfigKeyMap::new();
  config_map.insert("lineWidth".to_string(), ConfigKeyValue::from_i32(321));
  config_map.insert("json.lineWidth".to_string(), ConfigKeyValue::from_i32(0));
  config_map.insert("css.lineWidth".to_string(), ConfigKeyValue::from_i32(320));
  let result = resolve_config(config_map, &GlobalConfiguration::default());
  assert_eq!(
    get_diagnostic_property_names(&result.diagnostics),
    vec!["lineWidth", "json.lineWidth"]
  );
  assert_eq!(
    result.diagnostics[0].message,
    "Expected a line width between 1 and 320, but found 321."
  );
  assert_eq!(result.config.css_line_width, Some(320));
}

#[test]
fn unsupported_indent_width_is_a_config_diagnostic() {
  let global_config = GlobalConfiguration {
    indent_width: Some(25),
    ..Default::default()
  };
  let result = resolve_config(ConfigKeyMap::new(), &global_config);
  assert_eq!(get_diagnostic_property_names(&result.diagnostics), vec!["indentWidth"]);

  // a supported value in the plugin config is used instead
  let mut config_map = ConfigKeyMap::new();
  config_map.insert("indentWidth".to_string(), ConfigKeyValue::from_i32(4));
  let result = resolve_config(config_map, &global_config);
  assert!(result.diagnostics.is_empty());
  assert_eq!(result.config.javascript_indent_width, Some(4));

  let mut config_map = ConfigKeyMap::new();
  config_map.insert("indentSize".to_string(), ConfigKeyValue::from_i32(30));
  config_map.insert("json.indentWidth".to_string(), ConfigKeyValue::from_i32(25));
  config_map.insert("javascript.indentSize".to_string(), ConfigKeyValue::from_i32(24));
  let result = resolve_config(config_map, &GlobalConfiguration::default());
  assert_eq!(
    get_diagnostic_property_names(&result.diagnostics),
    vec!["indentSize", "json.indentWidth"]
  );
  assert_eq!(
    result.diagnostics[0].message,
    "Expected an indent width between 0 and 24, but found 30."
  );
  assert_eq!(result.config.javascript_indent_width, Some(24));
}

#[test]
fn css_modules_config_resolves() {
  let mut config_map = ConfigKeyMap::new();
  config_map.insert("css.cssModules".to_string(), ConfigKeyValue::from_bool(true));
  let global_config = GlobalConfiguration::default();
  let result = resolve_config(config_map, &global_config);
  assert!(result.diagnostics.is_empty());
  assert_eq!(result.config.css_css_modules, Some(true));
}

#[test]
fn range_inside_statement_only_formats_that_statement() {
  let text = "const a  =  1;\nconst b  =  2;\nconst c  =  3;\n";
  assert_eq!(
    format_range("file.ts", text, range_of(text, "b  =", "2;")),
    Some("const a  =  1;\nconst b = 2;\nconst c  =  3;\n".to_string())
  );
}

#[test]
fn range_spanning_statements_formats_each_statement() {
  let text = "function f() {\n\ta  ;\n\tb  ;\n\tc  ;\n\td  ;\n}\n";
  assert_eq!(
    format_range("file.ts", text, range_of(text, "b", "c")),
    Some("function f() {\n\ta  ;\n\tb;\n\tc;\n\td  ;\n}\n".to_string())
  );
}

#[test]
fn range_already_formatted_returns_no_change() {
  let text = "const a  =  1;\nconst b = 2;\nconst c  =  3;\n";
  assert_eq!(format_range("file.ts", text, range_of(text, "const b", "2;")), None);
  // an empty range has nothing to format
  let index = text.find('b').unwrap();
  assert_eq!(format_range("file.ts", text, index..index), None);
}

#[test]
fn range_after_multi_byte_chars() {
  let text = "const s  =  \"héllo 日本\";\nconst b  =  2;\nconst c  =  3;\n";
  assert_eq!(
    format_range("file.ts", text, range_of(text, "b  =", "2;")),
    Some("const s  =  \"héllo 日本\";\nconst b = 2;\nconst c  =  3;\n".to_string())
  );
}

#[test]
fn range_inside_multi_byte_char_is_widened() {
  let text = "const a  =  1;\nconst s  =  \"日本\";\n";
  let index = text.find('日').unwrap();
  assert_eq!(
    format_range("file.ts", text, index + 1..index + 2),
    Some("const a  =  1;\nconst s = \"日本\";\n".to_string())
  );
}

#[test]
fn range_past_end_of_text_is_clamped() {
  let text = "const a  =  1;\n";
  assert_eq!(
    format_range("file.ts", text, 0..1000),
    Some("const a = 1;\n".to_string())
  );
}

#[test]
fn range_json() {
  let text = "{\n\t\"a\":  [1,2],\n\t\"b\":  [3,4],\n\t\"c\":  [5,6]\n}\n";
  assert_eq!(
    format_range("file.json", text, range_of(text, "[3", "4]")),
    Some("{\n\t\"a\":  [1,2],\n\t\"b\":  [3, 4],\n\t\"c\":  [5,6]\n}\n".to_string())
  );
}

#[test]
fn range_css() {
  let text = "a {\n\tcolor:red;\n\tbackground:blue;\n}\nb { color:green; }\n";
  assert_eq!(
    format_range("file.css", text, range_of(text, "red", "blue")),
    Some("a {\n\tcolor: red;\n\tbackground: blue;\n}\nb { color:green; }\n".to_string())
  );
}

#[test]
fn range_graphql_is_not_supported() {
  let text = "query A { a }\nquery   B {   b   }\n";
  assert_eq!(format_range("file.graphql", text, 0..text.len()), None);
}

fn format_range(file_name: &str, text: &str, range: std::ops::Range<usize>) -> Option<String> {
  let config = Configuration {
    css_enabled: Some(true),
    graphql_enabled: Some(true),
    ..Default::default()
  };
  format_text_range(&PathBuf::from(file_name), text, range, &config).unwrap()
}

/// Gets the range from the start of `start` to the end of the first `end` after it.
fn range_of(text: &str, start: &str, end: &str) -> std::ops::Range<usize> {
  let start = text.find(start).unwrap();
  let end = start + text[start..].find(end).unwrap() + end.len();
  start..end
}

fn get_diagnostic_property_names(diagnostics: &[ConfigurationDiagnostic]) -> Vec<&str> {
  diagnostics.iter().map(|d| d.property_name.as_str()).collect()
}
