use biome_css_formatter::context::CssFormatOptions;
use biome_css_parser::CssModulesKind;
use biome_css_parser::CssParserOptions;
use biome_diagnostics::Category;
use biome_diagnostics::Diagnostic;
use biome_diagnostics::DiagnosticTags;
use biome_diagnostics::LineIndex;
use biome_diagnostics::LineIndexBuf;
use biome_diagnostics::Location;
use biome_diagnostics::LogCategory;
use biome_diagnostics::PrintDiagnostic;
use biome_diagnostics::Severity;
use biome_diagnostics::SourceCode;
use biome_diagnostics::Visit;
use biome_diagnostics::console;
use biome_diagnostics::termcolor;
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
use std::io::Write;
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
/// does, with the code they're about, and like it, only the first
/// [`MAX_DIAGNOSTICS`] of them.
fn parse_error(diagnostics: Vec<ParseDiagnostic>, input_text: &str) -> FormatError {
  // Each code frame looks up its lines in this. Without one, Biome makes it again
  // for every frame.
  let line_index = LineIndexBuf::from_source_text(input_text);
  let source_code = SourceCode {
    text: input_text,
    line_starts: Some(&*line_index),
  };
  let mut buffer = termcolor::Buffer::no_color();
  for (i, diagnostic) in diagnostics.iter().take(MAX_DIAGNOSTICS).enumerate() {
    if i > 0 {
      buffer.write_all(b"\n").unwrap();
    }
    // what `biome_diagnostics::print_diagnostic_to_string` prints, which needs a
    // diagnostic with its own copy of the source code
    let diagnostic = WithSourceCode {
      diagnostic,
      source_code,
    };
    console::fmt::Display::fmt(
      &PrintDiagnostic::verbose(&diagnostic),
      &mut console::fmt::Formatter::new(&mut console::fmt::Termcolor(&mut buffer)),
    )
    .unwrap();
    buffer.write_all(b"\n").unwrap();
  }
  let not_shown = diagnostics.len().saturating_sub(MAX_DIAGNOSTICS);
  if not_shown > 0 {
    write!(buffer, "\nDiagnostics not shown: {not_shown}.").unwrap();
  }
  // the printer only writes text, and a panic here would stop the whole dprint run
  let text =
    String::from_utf8(buffer.into_inner()).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned());
  FormatError::Parse(text)
}

/// A parse diagnostic with the source code it's about, which is what Biome
/// needs to print code frames. Unlike
/// [`biome_diagnostics::DiagnosticExt::with_file_source_code`],
/// it borrows the code instead of copying it, and it moves spans to where the
/// code frame can show them.
#[derive(Debug)]
struct WithSourceCode<'a> {
  diagnostic: &'a ParseDiagnostic,
  source_code: SourceCode<&'a str, &'a LineIndex>,
}

impl Diagnostic for WithSourceCode<'_> {
  fn category(&self) -> Option<&'static Category> {
    Diagnostic::category(self.diagnostic)
  }

  fn severity(&self) -> Severity {
    Diagnostic::severity(self.diagnostic)
  }

  fn description(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    Diagnostic::description(self.diagnostic, fmt)
  }

  fn message(&self, fmt: &mut console::fmt::Formatter<'_>) -> std::io::Result<()> {
    Diagnostic::message(self.diagnostic, fmt)
  }

  fn advices(&self, visitor: &mut dyn Visit) -> std::io::Result<()> {
    Diagnostic::advices(
      self.diagnostic,
      &mut WithSourceCodeVisitor {
        visitor,
        source_code: self.source_code,
      },
    )
  }

  fn verbose_advices(&self, visitor: &mut dyn Visit) -> std::io::Result<()> {
    Diagnostic::verbose_advices(
      self.diagnostic,
      &mut WithSourceCodeVisitor {
        visitor,
        source_code: self.source_code,
      },
    )
  }

  fn location(&self) -> Location<'_> {
    with_source_code(Diagnostic::location(self.diagnostic), self.source_code)
  }

  fn tags(&self) -> DiagnosticTags {
    Diagnostic::tags(self.diagnostic)
  }
}

/// Gives the code frames of a parse diagnostic's advices the source code. A
/// parse diagnostic's advices only have logs, lists and code frames.
struct WithSourceCodeVisitor<'a, 'v> {
  visitor: &'v mut dyn Visit,
  source_code: SourceCode<&'a str, &'a LineIndex>,
}

impl Visit for WithSourceCodeVisitor<'_, '_> {
  fn record_log(&mut self, category: LogCategory, text: &dyn console::fmt::Display) -> std::io::Result<()> {
    self.visitor.record_log(category, text)
  }

  fn record_list(&mut self, list: &[&dyn console::fmt::Display]) -> std::io::Result<()> {
    self.visitor.record_list(list)
  }

  fn record_frame(&mut self, location: Location<'_>) -> std::io::Result<()> {
    self.visitor.record_frame(with_source_code(location, self.source_code))
  }
}

fn with_source_code<'a>(location: Location<'a>, source_code: SourceCode<&'a str, &'a LineIndex>) -> Location<'a> {
  Location {
    span: location.span.map(|span| printable_span(source_code, span)),
    source_code: Some(source_code),
    ..location
  }
}

/// Moves a span to where Biome's code frame can show it, since it panics on a
/// span that starts or ends inside a character, and on a span over more than one
/// line that starts on the `\n` of a `\r\n` or ends in the indentation of a line.
/// Some of Biome's parsers report spans like these (ex. the line break after the
/// `1.` of a JSON number). Other spans are kept as they are.
fn printable_span(source_code: SourceCode<&str, &LineIndex>, span: TextRange) -> TextRange {
  let text = source_code.text;
  let bytes = text.as_bytes();
  let mut end = text.ceil_char_boundary(usize::from(span.end()).min(text.len()));
  let mut start = text.floor_char_boundary(usize::from(span.start()).min(end));
  let end_line_start = source_code
    .line_starts
    .and_then(|line_starts| {
      let line = line_starts.partition_point(|line_start| usize::from(*line_start) <= end);
      line_starts.get(line.checked_sub(1)?)
    })
    .map_or(0, |line_start| usize::from(*line_start));
  if end_line_start > start {
    // the first line is marked from the start to the end of the line, which is
    // before its line break
    if start > 0 && bytes[start - 1] == b'\r' && bytes.get(start) == Some(&b'\n') {
      start -= 1;
    }
    // and the last line from the end of its indentation to the end
    let line = &text[end_line_start..];
    let line = &line[..line.find(['\r', '\n']).unwrap_or(line.len())];
    let indent_end = end_line_start + line.len() - line.trim_start().len();
    if end < indent_end {
      // end after the last character of a line before instead
      end = text[..end_line_start].trim_end_matches(['\r', '\n']).len().max(start);
    }
  }
  TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32))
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
  fn printable_span_moves_spans_a_code_frame_cannot_show() {
    let printable = |text: &str, start: u32, end: u32| {
      let line_index = LineIndexBuf::from_source_text(text);
      let source_code = SourceCode {
        text,
        line_starts: Some(&*line_index),
      };
      let span = printable_span(source_code, TextRange::new(start.into(), end.into()));
      (u32::from(span.start()), u32::from(span.end()))
    };
    // widened to the whole character
    assert_eq!(printable("a\u{a0}b", 2, 2), (1, 3));
    // clamped to the text
    assert_eq!(printable("ab", 1, 9), (1, 2));
    // starts at the `\r` instead of the `\n` of a `\r\n`
    assert_eq!(printable("a\r\nb", 2, 4), (1, 4));
    // ends at the end of the line before instead of in the indentation of the next one
    assert_eq!(printable("a\n  b", 1, 2), (1, 1));
    assert_eq!(printable("a\r\n  b", 0, 4), (0, 1));
    assert_eq!(printable("a\n\n\t\tb", 0, 4), (0, 1));
    // a whitespace-only line is all indentation
    assert_eq!(printable("a\n   \nb", 0, 3), (0, 1));
    // kept as they are
    assert_eq!(printable("a\n  b", 0, 5), (0, 5));
    assert_eq!(printable("a\nb", 0, 2), (0, 2));
    assert_eq!(printable("  a  b", 1, 4), (1, 4));
    // a span on one line can start on the `\n` of a `\r\n`
    assert_eq!(printable("a\r\nb", 2, 2), (2, 2));
    // a lone `\r` is a line break too
    assert_eq!(printable("a\r  b", 0, 3), (0, 1));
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
