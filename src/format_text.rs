use biome_css_formatter::context::CssFormatOptions;
use biome_css_parser::CssModulesKind;
use biome_css_parser::CssParserOptions;
use biome_diagnostics::console::MarkupBuf;
use biome_diagnostics::console::fmt::Display as _;
use biome_diagnostics::console::fmt::Formatter;
use biome_formatter::IndentStyle;
use biome_formatter::IndentWidth;
use biome_formatter::LineEnding;
use biome_formatter::LineWidth;
use biome_formatter::QuoteStyle;
use biome_formatter::rowan::Printed;
use biome_graphql_formatter::context::GraphqlFormatOptions;
use biome_js_formatter::context::ArrowParentheses;
use biome_js_formatter::context::JsFormatOptions;
use biome_js_formatter::context::QuoteProperties;
use biome_js_formatter::context::Semicolons;
use biome_js_formatter::context::TrailingCommas;
use biome_js_parser::JsParserOptions;
use biome_json_formatter::context::JsonFormatOptions;
use biome_json_parser::JsonParserOptions;
use biome_json_parser::ParseDiagnostic;
use biome_json_parser::parse_json;
use biome_languages::CssFileSource;
use biome_languages::JsFileSource;
use biome_text_size::TextRange;
use biome_text_size::TextSize;
use camino::Utf8Path;
use dprint_core::configuration::NewLineKind;
use dprint_core::configuration::resolve_new_line_kind;
use std::fmt::Write;
use std::ops::Range;
use std::path::Path;

use crate::configuration::Configuration;
use crate::configuration::Language;

/// Error that occurs while formatting.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
  /// The file could not be parsed.
  #[error("{0}")]
  Parse(String),
  /// The provided configuration was not valid.
  #[error("{0}")]
  Config(String),
  /// Biome failed to format the file.
  #[error(transparent)]
  Format(#[from] biome_formatter::FormatError),
  /// Biome failed to print the formatted file.
  #[error(transparent)]
  Print(#[from] biome_formatter::PrintError),
}

pub fn format_text(file_path: &Path, input_text: &str, config: &Configuration) -> Result<Option<String>, FormatError> {
  format(file_path, input_text, None, config)
}

/// Formats only the syntax nodes that the provided byte range overlaps, leaving the rest of the text as it was.
///
/// Biome widens the range to the closest nodes it can format on their own (JavaScript and TypeScript statements and
/// declarations, JSON values, or CSS rules, declarations and values) and keeps the indentation those nodes already
/// had. GraphQL isn't supported and returns `None`.
pub fn format_text_range(
  file_path: &Path,
  input_text: &str,
  range: Range<usize>,
  config: &Configuration,
) -> Result<Option<String>, FormatError> {
  let range = clamp_to_char_boundaries(input_text, range);
  let (Ok(start), Ok(end)) = (TextSize::try_from(range.start), TextSize::try_from(range.end)) else {
    return Ok(None);
  };
  format(file_path, input_text, Some(TextRange::new(start, end)), config)
}

fn format(
  file_path: &Path,
  input_text: &str,
  range: Option<TextRange>,
  config: &Configuration,
) -> Result<Option<String>, FormatError> {
  let lower_ext = file_path
    .extension()
    .and_then(|ext| ext.to_str())
    .map(|s| s.to_lowercase());
  let Some(language) = lower_ext.as_deref().and_then(Language::from_extension) else {
    return Ok(None);
  };
  if !config.is_language_enabled(language) {
    return Ok(None);
  }
  let line_ending = resolve_line_ending(config.line_ending, input_text);
  let output = match language {
    Language::Json | Language::Jsonc => {
      let tree = parse_json(
        input_text,
        JsonParserOptions {
          allow_comments: true,
          allow_trailing_commas: true,
        },
      );
      if tree.has_errors() {
        let trimmed_text = input_text.trim();
        if trimmed_text.is_empty() {
          // only formatting the whole file trims the whitespace
          return Ok(if range.is_some() || trimmed_text == input_text {
            None
          } else {
            Some(trimmed_text.to_string())
          });
        }
        return Err(parse_error(tree.into_diagnostics(), input_text));
      }

      let options = build_json_options(config, line_ending, is_package_json(file_path))?;
      let syntax = tree.syntax();
      match range {
        Some(range) => {
          let printed = biome_json_formatter::format_range(options, &syntax, range)?;
          return Ok(splice_printed_range(input_text, printed));
        }
        None => biome_json_formatter::format_node(options, &syntax)?
          .print()?
          .into_code(),
      }
    }
    Language::JavaScript | Language::TypeScript => {
      let file_path = file_path.to_string_lossy();
      let file_path = Utf8Path::new(&file_path);
      let Ok(syntax) = JsFileSource::try_from(file_path) else {
        return Ok(None);
      };

      let options = build_js_options(config, syntax, line_ending)?;
      let tree = biome_js_parser::parse(
        input_text,
        syntax,
        JsParserOptions {
          parse_class_parameter_decorators: true,
        },
      );
      if tree.has_errors() {
        return Err(parse_error(tree.into_diagnostics(), input_text));
      }
      let syntax = tree.syntax();
      match range {
        Some(range) => {
          let printed = biome_js_formatter::format_range(options, &syntax, range)?;
          return Ok(splice_printed_range(input_text, printed));
        }
        None => biome_js_formatter::format_node(options, &syntax, Vec::new())?
          .print()?
          .into_code(),
      }
    }
    Language::Css => {
      let file_path = file_path.to_string_lossy();
      let file_path = Utf8Path::new(&file_path);
      let Ok(syntax) = CssFileSource::try_from(file_path) else {
        return Ok(None);
      };

      let options = build_css_options(config, syntax, line_ending)?;
      let tree = biome_css_parser::parse_css(
        input_text,
        syntax,
        CssParserOptions {
          allow_wrong_line_comments: true,
          css_modules: if config.css_css_modules.unwrap_or(false) {
            CssModulesKind::Classic
          } else {
            CssModulesKind::None
          },
          tailwind_directives: config.css_tailwind_directives.unwrap_or(false),
        },
      );
      if tree.has_errors() {
        return Err(parse_error(tree.into_diagnostics(), input_text));
      }
      let syntax = tree.syntax();
      match range {
        Some(range) => {
          let printed = biome_css_formatter::format_range(options, &syntax, range)?;
          return Ok(splice_printed_range(input_text, printed));
        }
        None => biome_css_formatter::format_node(options, &syntax)?.print()?.into_code(),
      }
    }
    Language::Graphql => {
      // Biome hasn't implemented range formatting for GraphQL yet. It formats the innermost node
      // the range touches and guesses its indentation from the whitespace before it on the line,
      // which mangles nodes that don't start a line.
      if range.is_some() {
        return Ok(None);
      }
      let options = build_graphql_options(config, line_ending)?;
      let tree = biome_graphql_parser::parse_graphql(input_text);
      if tree.has_errors() {
        return Err(parse_error(tree.into_diagnostics(), input_text));
      }
      let formatted = biome_graphql_formatter::format_node(options, &tree.syntax())?;
      formatted.print()?.into_code()
    }
  };
  if output == input_text {
    Ok(None)
  } else {
    Ok(Some(output))
  }
}

/// Replaces the part of the input that Biome formatted with the formatted text.
///
/// Returns `None` when nothing changed.
fn splice_printed_range(input_text: &str, printed: Printed) -> Option<String> {
  // no range means there was nothing to format
  let source_range = printed.range()?;
  let source_range = usize::from(source_range.start())..usize::from(source_range.end());
  let old_text = input_text.get(source_range.clone())?;
  let new_text = printed.as_code();
  if old_text == new_text {
    return None;
  }
  let mut formatted = String::with_capacity(input_text.len() - old_text.len() + new_text.len());
  formatted.push_str(&input_text[..source_range.start]);
  formatted.push_str(new_text);
  formatted.push_str(&input_text[source_range.end..]);
  Some(formatted)
}

/// Gets the line ending Biome should use, picking the one the file already uses for `auto`.
fn resolve_line_ending(line_ending: Option<crate::configuration::LineEnding>, input_text: &str) -> Option<LineEnding> {
  Some(match line_ending? {
    crate::configuration::LineEnding::Lf => LineEnding::Lf,
    crate::configuration::LineEnding::Cr => LineEnding::Cr,
    crate::configuration::LineEnding::Crlf => LineEnding::Crlf,
    crate::configuration::LineEnding::Auto => match resolve_new_line_kind(input_text, NewLineKind::Auto) {
      "\r\n" => LineEnding::Crlf,
      _ => LineEnding::Lf,
    },
  })
}

/// Gets if the file is a `package.json`, which Biome recognizes by its name in any case.
fn is_package_json(file_path: &Path) -> bool {
  file_path
    .file_name()
    .and_then(|name| name.to_str())
    .is_some_and(|name| name.eq_ignore_ascii_case("package.json"))
}

/// The number of diagnostics Biome's CLI shows by default. A file with code
/// that isn't the language of its extension can have many thousands.
const MAX_DIAGNOSTICS: usize = 20;

/// Gets the error for parse diagnostics, which shows them the way Biome's CLI
/// does, with where each one is, and like it, only the first [`MAX_DIAGNOSTICS`]
/// of them.
fn parse_error(diagnostics: Vec<ParseDiagnostic>, input_text: &str) -> FormatError {
  // Biome only shows the code a diagnostic is about when the diagnostic has the
  // source code, and its code frames panic on some of the spans its parsers
  // report, which would stop the whole dprint run. So the message says where
  // the diagnostic is instead.
  let line_starts = LineStarts::new(input_text);
  let not_shown = diagnostics.len().saturating_sub(MAX_DIAGNOSTICS);
  let mut text = String::new();
  for (i, mut diagnostic) in diagnostics.into_iter().take(MAX_DIAGNOSTICS).enumerate() {
    if i > 0 {
      text.push('\n');
    }
    if let Some(span) = diagnostic.span() {
      let (line, column) = line_starts.position(input_text, usize::from(span.start()));
      // added to the markup of the message, since its description has been through
      // Biome's sanitizer already, and a message can be empty
      let mut message = MarkupBuf::default();
      diagnostic.message.fmt(&mut Formatter::new(&mut message)).unwrap();
      let separator = if message.is_empty() { "" } else { "\n" };
      Formatter::new(&mut message)
        .write_fmt(format_args!("{separator}at line {line}, column {column}"))
        .unwrap();
      diagnostic.message.set_message(message);
    }
    let diagnostic = biome_diagnostics::Error::from(diagnostic);
    text.push_str(&biome_diagnostics::print_diagnostic_to_string(&diagnostic));
  }
  if not_shown > 0 {
    write!(text, "\nDiagnostics not shown: {not_shown}.").unwrap();
  }
  FormatError::Parse(text)
}

/// Where each line of a text starts, to find the positions of offsets in it
/// without going over the text again for each one.
struct LineStarts(Vec<usize>);

impl LineStarts {
  /// Finds the lines, which end at a `\n`, a `\r\n` or a `\r`.
  fn new(text: &str) -> Self {
    let bytes = text.as_bytes();
    let line_starts = text
      .match_indices(['\n', '\r'])
      .filter(|(index, _)| !(bytes[*index] == b'\r' && bytes.get(index + 1) == Some(&b'\n')))
      .map(|(index, _)| index + 1);
    Self(std::iter::once(0).chain(line_starts).collect())
  }

  /// Gets the one-based line and column of a byte offset in the text, where the
  /// column counts characters.
  fn position(&self, text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
      offset -= 1;
    }
    // the `\n` of a `\r\n` is where the line ends, like its `\r`
    if offset > 0 && text.as_bytes()[offset - 1] == b'\r' && text.as_bytes().get(offset) == Some(&b'\n') {
      offset -= 1;
    }
    // the first line starts at 0, so this is at least 1
    let line = self.0.partition_point(|line_start| *line_start <= offset);
    let column = text[self.0[line - 1]..offset].chars().count() + 1;
    (line, column)
  }
}

fn build_json_options(
  config: &Configuration,
  line_ending: Option<LineEnding>,
  is_package_json: bool,
) -> Result<JsonFormatOptions, FormatError> {
  let mut options = JsonFormatOptions::default();
  if let Some(indent_style) = config.json_indent_style {
    options = options.with_indent_style(match indent_style {
      crate::configuration::IndentStyle::Tab => IndentStyle::Tab,
      crate::configuration::IndentStyle::Space => IndentStyle::Space,
    });
  }
  if let Some(indent_width) = config.json_indent_width {
    options = options.with_indent_width(
      IndentWidth::try_from(indent_width)
        .map_err(|err| FormatError::Config(format!("{} (Value: {})", err, indent_width)))?,
    );
  }
  if let Some(line_ending) = line_ending {
    options = options.with_line_ending(line_ending);
  }
  if let Some(line_width) = config.json_line_width {
    options = options.with_line_width(
      LineWidth::try_from(line_width).map_err(|err| FormatError::Config(format!("{} (Value: {})", err, line_width)))?,
    );
  }
  if let Some(value) = config.json_delimiter_spacing {
    options = options.with_delimiter_spacing(value.into());
  }
  if let Some(value) = config.json_trailing_newline {
    options = options.with_trailing_newline(value.into());
  }
  if let Some(value) = config.json_expand {
    options = options.with_expand(match value {
      crate::configuration::Expand::Auto => biome_formatter::Expand::Auto,
      crate::configuration::Expand::Always => biome_formatter::Expand::Always,
      crate::configuration::Expand::Never => biome_formatter::Expand::Never,
    });
  } else if is_package_json {
    // like Biome, which expands everything in a package.json the way npm writes it
    options = options.with_expand(biome_formatter::Expand::Always);
  }
  if let Some(value) = config.json_trailing_commas {
    options = options.with_trailing_commas(match value {
      crate::configuration::JsonTrailingCommas::None => biome_json_formatter::context::TrailingCommas::None,
      crate::configuration::JsonTrailingCommas::All => biome_json_formatter::context::TrailingCommas::All,
    });
  }
  if let Some(value) = config.json_bracket_spacing {
    options = options.with_bracket_spacing(value.into());
  }

  Ok(options)
}

fn build_css_options(
  config: &Configuration,
  syntax: CssFileSource,
  line_ending: Option<LineEnding>,
) -> Result<CssFormatOptions, FormatError> {
  let mut options = CssFormatOptions::new(syntax);
  if let Some(indent_style) = config.css_indent_style {
    options = options.with_indent_style(match indent_style {
      crate::configuration::IndentStyle::Tab => IndentStyle::Tab,
      crate::configuration::IndentStyle::Space => IndentStyle::Space,
    });
  }
  if let Some(indent_width) = config.css_indent_width {
    options = options.with_indent_width(
      IndentWidth::try_from(indent_width)
        .map_err(|err| FormatError::Config(format!("{} (Value: {})", err, indent_width)))?,
    );
  }
  if let Some(line_width) = config.css_line_width {
    options = options.with_line_width(
      LineWidth::try_from(line_width).map_err(|err| FormatError::Config(format!("{} (Value: {})", err, line_width)))?,
    );
  }
  if let Some(quote_style) = &config.css_quote_style {
    options = options.with_quote_style(match quote_style {
      crate::configuration::QuoteStyle::Single => QuoteStyle::Single,
      crate::configuration::QuoteStyle::Double => QuoteStyle::Double,
    })
  }
  if let Some(value) = config.css_delimiter_spacing {
    options = options.with_delimiter_spacing(value.into());
  }
  if let Some(value) = config.css_trailing_newline {
    options = options.with_trailing_newline(value.into());
  }
  if let Some(line_ending) = line_ending {
    options = options.with_line_ending(line_ending);
  }

  Ok(options)
}

fn build_graphql_options(
  config: &Configuration,
  line_ending: Option<LineEnding>,
) -> Result<GraphqlFormatOptions, FormatError> {
  let mut options = GraphqlFormatOptions::new();
  if let Some(indent_style) = config.graphql_indent_style {
    options = options.with_indent_style(match indent_style {
      crate::configuration::IndentStyle::Tab => IndentStyle::Tab,
      crate::configuration::IndentStyle::Space => IndentStyle::Space,
    });
  }
  if let Some(indent_width) = config.graphql_indent_width {
    options = options.with_indent_width(
      IndentWidth::try_from(indent_width)
        .map_err(|err| FormatError::Config(format!("{} (Value: {})", err, indent_width)))?,
    );
  }
  if let Some(line_width) = config.graphql_line_width {
    options = options.with_line_width(
      LineWidth::try_from(line_width).map_err(|err| FormatError::Config(format!("{} (Value: {})", err, line_width)))?,
    );
  }
  if let Some(quote_style) = &config.graphql_quote_style {
    options = options.with_quote_style(match quote_style {
      crate::configuration::QuoteStyle::Single => QuoteStyle::Single,
      crate::configuration::QuoteStyle::Double => QuoteStyle::Double,
    })
  }
  if let Some(bracket_spacing) = config.graphql_bracket_spacing {
    options = options.with_bracket_spacing(bracket_spacing.into());
  }
  if let Some(value) = config.graphql_trailing_newline {
    options = options.with_trailing_newline(value.into());
  }
  if let Some(line_ending) = line_ending {
    options = options.with_line_ending(line_ending);
  }

  Ok(options)
}

fn build_js_options(
  config: &Configuration,
  syntax: JsFileSource,
  line_ending: Option<LineEnding>,
) -> Result<JsFormatOptions, FormatError> {
  let mut options = JsFormatOptions::new(syntax);
  if let Some(line_ending) = line_ending {
    options = options.with_line_ending(line_ending);
  }
  if let Some(indent_style) = config.javascript_indent_style {
    options = options.with_indent_style(match indent_style {
      crate::configuration::IndentStyle::Tab => IndentStyle::Tab,
      crate::configuration::IndentStyle::Space => IndentStyle::Space,
    });
  }
  if let Some(indent_width) = config.javascript_indent_width {
    options = options.with_indent_width(
      IndentWidth::try_from(indent_width)
        .map_err(|err| FormatError::Config(format!("{} (Value: {})", err, indent_width)))?,
    );
  }
  if let Some(line_width) = config.javascript_line_width {
    options = options.with_line_width(
      LineWidth::try_from(line_width).map_err(|err| FormatError::Config(format!("{} (Value: {})", err, line_width)))?,
    );
  }

  if let Some(semi_colons) = config.semicolons {
    options = options.with_semicolons(match semi_colons {
      crate::configuration::Semicolons::AsNeeded => Semicolons::AsNeeded,
      crate::configuration::Semicolons::Always => Semicolons::Always,
    })
  }

  if let Some(quote_style) = &config.javascript_quote_style {
    options = options.with_quote_style(match quote_style {
      crate::configuration::QuoteStyle::Single => QuoteStyle::Single,
      crate::configuration::QuoteStyle::Double => QuoteStyle::Double,
    })
  }

  if let Some(quote_style) = &config.jsx_quote_style {
    options = options.with_jsx_quote_style(match quote_style {
      crate::configuration::QuoteStyle::Single => QuoteStyle::Single,
      crate::configuration::QuoteStyle::Double => QuoteStyle::Double,
    })
  }

  if let Some(quote_properties) = &config.quote_properties {
    options = options.with_quote_properties(match quote_properties {
      crate::configuration::QuoteProperties::AsNeeded => QuoteProperties::AsNeeded,
      crate::configuration::QuoteProperties::Preserve => QuoteProperties::Preserve,
    })
  }

  if let Some(arrow_parens) = &config.arrow_parentheses {
    options = options.with_arrow_parentheses(match arrow_parens {
      crate::configuration::ArrowParentheses::Always => ArrowParentheses::Always,
      crate::configuration::ArrowParentheses::AsNeeded => ArrowParentheses::AsNeeded,
    })
  }

  if let Some(trailing_commas) = &config.trailing_commas {
    options = options.with_trailing_commas(match trailing_commas {
      crate::configuration::TrailingComma::All => TrailingCommas::All,
      crate::configuration::TrailingComma::Es5 => TrailingCommas::Es5,
      crate::configuration::TrailingComma::None => TrailingCommas::None,
    })
  }

  if let Some(bracket_spacing) = &config.javascript_bracket_spacing {
    options = options.with_bracket_spacing((*bracket_spacing).into());
  }

  if let Some(bracket_same_line) = &config.bracket_same_line {
    options = options.with_bracket_same_line((*bracket_same_line).into());
  }

  if let Some(value) = config.javascript_delimiter_spacing {
    options = options.with_delimiter_spacing(value.into());
  }
  if let Some(value) = config.javascript_trailing_newline {
    options = options.with_trailing_newline(value.into());
  }
  if let Some(value) = config.javascript_attribute_position {
    options = options.with_attribute_position(match value {
      crate::configuration::AttributePosition::Auto => biome_formatter::AttributePosition::Auto,
      crate::configuration::AttributePosition::Multiline => biome_formatter::AttributePosition::Multiline,
    });
  }
  if let Some(value) = config.javascript_expand {
    options = options.with_expand(match value {
      crate::configuration::Expand::Auto => biome_formatter::Expand::Auto,
      crate::configuration::Expand::Always => biome_formatter::Expand::Always,
      crate::configuration::Expand::Never => biome_formatter::Expand::Never,
    });
  }
  if let Some(value) = config.javascript_operator_linebreak {
    options = options.with_operator_linebreak(match value {
      crate::configuration::OperatorLinebreak::After => biome_js_formatter::context::OperatorLinebreak::After,
      crate::configuration::OperatorLinebreak::Before => biome_js_formatter::context::OperatorLinebreak::Before,
    });
  }

  Ok(options)
}

/// Clamps the range to the text and widens it to the nearest char boundaries.
fn clamp_to_char_boundaries(text: &str, range: Range<usize>) -> Range<usize> {
  let mut end = range.end.min(text.len());
  let mut start = range.start.min(end);
  while !text.is_char_boundary(start) {
    start -= 1;
  }
  while !text.is_char_boundary(end) {
    end += 1;
  }
  start..end
}

#[cfg(test)]
mod test {
  use super::*;

  #[test]
  fn gets_positions() {
    let position = |text: &str, offset: usize| LineStarts::new(text).position(text, offset);
    assert_eq!(position("ab\ncd", 0), (1, 1));
    assert_eq!(position("ab\ncd", 4), (2, 2));
    // the column counts characters
    assert_eq!(position("é\néa", 5), (2, 2));
    // an offset inside a character is the character's
    assert_eq!(position("aé", 2), (1, 2));
    // an offset past the end is the end
    assert_eq!(position("ab\ncd", 99), (2, 3));
    // a `\r\n` is one line break, which the line ends at
    assert_eq!(position("ab\r\ncd", 4), (2, 1));
    assert_eq!(position("ab\r\ncd", 3), (1, 3));
    assert_eq!(position("ab\r\ncd", 2), (1, 3));
    // and so is a `\r` on its own
    assert_eq!(position("a\rb\r\r\nc", 2), (2, 1));
    assert_eq!(position("a\rb\r\r\nc", 6), (4, 1));
  }

  #[test]
  fn handles_bom() {
    let input = "\u{FEFF}{}";
    let config = crate::configuration::Configuration::default();
    let result = format_text(std::path::Path::new("test.json"), input, &config)
      .unwrap()
      .unwrap();
    // biome chooses to keep the bom so respect that
    assert_eq!(result, "\u{FEFF}{}\n");
  }

  /// The schema is written by hand, so this catches its defaults drifting from Biome's.
  #[test]
  fn schema_defaults_match_biome_defaults() {
    use crate::configuration::resolve_config;
    use dprint_core::configuration::ConfigKeyMap;
    use dprint_core::configuration::GlobalConfiguration;

    let schema: serde_json::Value = serde_json::from_str(include_str!("../deployment/schema.json")).unwrap();
    let definitions = &schema["definitions"];
    let defaults = schema["properties"]
      .as_object()
      .unwrap()
      .iter()
      .map(|(name, property)| {
        let property = match property["$ref"].as_str() {
          Some(reference) => &definitions[reference.strip_prefix("#/definitions/").unwrap()],
          None => property,
        };
        let default = property
          .get("default")
          .unwrap_or_else(|| panic!("no default for {name}"));
        (name.clone(), default.clone())
      })
      .collect::<serde_json::Map<_, _>>();
    let defaults: ConfigKeyMap = serde_json::from_value(defaults.into()).unwrap();
    let result = resolve_config(defaults, &GlobalConfiguration::default());
    assert!(result.diagnostics.is_empty(), "{}", result.diagnostics[0].message);
    let schema_config = result.config;
    let default_config = Configuration::default();

    for language in Language::ALL {
      assert_eq!(
        schema_config.is_language_enabled(language),
        default_config.is_language_enabled(language),
        "{language:?}"
      );
    }
    let line_ending = |config: &Configuration| resolve_line_ending(config.line_ending, "");
    let js_options = |config: &Configuration, syntax| build_js_options(config, syntax, line_ending(config)).unwrap();
    for syntax in [
      JsFileSource::js_module(),
      JsFileSource::jsx(),
      JsFileSource::ts(),
      JsFileSource::tsx(),
    ] {
      assert_eq!(js_options(&schema_config, syntax), js_options(&default_config, syntax));
    }
    // the default here is for other files, since a package.json defaults to `always` (covered by the specs)
    let json_options = |config: &Configuration| build_json_options(config, line_ending(config), false).unwrap();
    assert_eq!(json_options(&schema_config), json_options(&default_config));
    let css_options =
      |config: &Configuration| build_css_options(config, CssFileSource::css(), line_ending(config)).unwrap();
    assert_eq!(css_options(&schema_config), css_options(&default_config));
    let graphql_options = |config: &Configuration| build_graphql_options(config, line_ending(config)).unwrap();
    assert_eq!(graphql_options(&schema_config), graphql_options(&default_config));
    // these are parser options that default to off in `format`
    assert_eq!(schema_config.css_css_modules, Some(false));
    assert_eq!(schema_config.css_tailwind_directives, Some(false));
  }
}
