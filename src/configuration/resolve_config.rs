use super::Configuration;
use super::IndentStyle;
use super::LineEnding;
use biome_formatter::IndentWidth;
use biome_formatter::LineWidth;
use dprint_core::configuration::*;

/// Resolves configuration from a collection of key value strings.
///
/// # Example
///
/// ```
/// use dprint_core::configuration::ConfigKeyMap;
/// use dprint_core::configuration::resolve_global_config;
/// use dprint_plugin_biome::configuration::resolve_config;
///
/// let mut config_map = ConfigKeyMap::new(); // get a collection of key value pairs from somewhere
/// let global_config_result = resolve_global_config(&mut config_map);
///
/// // check global_config_result.diagnostics here...
///
/// let config_result = resolve_config(
///     config_map,
///     &global_config_result.config
/// );
///
/// // check config_result.diagnostics here and use config_result.config
/// ```
pub fn resolve_config(
  config: ConfigKeyMap,
  global_config: &GlobalConfiguration,
) -> ResolveConfigurationResult<Configuration> {
  let mut diagnostics = Vec::new();
  let mut config = config;
  let indent_style = get_nullable_value(&mut config, "indentStyle", &mut diagnostics).or(global_config.use_tabs.map(
    |value| match value {
      true => IndentStyle::Tab,
      false => IndentStyle::Space,
    },
  ));
  let indent_width = get_indent_width(&mut config, "indentWidth", &mut diagnostics)
    .or_else(|| get_indent_width(&mut config, "indentSize", &mut diagnostics))
    .or(global_config.indent_width);
  let line_width = get_line_width(&mut config, "lineWidth", &mut diagnostics).or(
    global_config
      .line_width
      .map(|l| std::cmp::min(u16::MAX as u32, l) as u16),
  );
  let quote_style = get_nullable_value(&mut config, "quoteStyle", &mut diagnostics);
  let jsx_quote_style = get_nullable_value(&mut config, "jsxQuoteStyle", &mut diagnostics);
  let bracket_spacing = get_nullable_value(&mut config, "bracketSpacing", &mut diagnostics);

  let resolved_config = Configuration {
    line_ending: get_nullable_value(&mut config, "lineEnding", &mut diagnostics).or(
      match global_config.new_line_kind {
        Some(NewLineKind::CarriageReturnLineFeed) => Some(LineEnding::Crlf),
        Some(NewLineKind::LineFeed) => Some(LineEnding::Lf),
        Some(NewLineKind::Auto) => Some(LineEnding::Auto),
        None => None,
      },
    ),
    css_delimiter_spacing: get_nullable_value(&mut config, "css.delimiterSpacing", &mut diagnostics),
    css_trailing_newline: get_nullable_value(&mut config, "css.trailingNewline", &mut diagnostics),
    css_enabled: get_nullable_value(&mut config, "css.enabled", &mut diagnostics),
    css_indent_width: get_indent_width(&mut config, "css.indentWidth", &mut diagnostics).or(indent_width),
    css_line_width: get_line_width(&mut config, "css.lineWidth", &mut diagnostics).or(line_width),
    css_quote_style: get_nullable_value(&mut config, "css.quoteStyle", &mut diagnostics).or(quote_style),
    css_indent_style: get_nullable_value(&mut config, "css.indentStyle", &mut diagnostics).or(indent_style),
    graphql_trailing_newline: get_nullable_value(&mut config, "graphql.trailingNewline", &mut diagnostics),
    graphql_enabled: get_nullable_value(&mut config, "graphql.enabled", &mut diagnostics),
    graphql_indent_width: get_indent_width(&mut config, "graphql.indentWidth", &mut diagnostics).or(indent_width),
    graphql_line_width: get_line_width(&mut config, "graphql.lineWidth", &mut diagnostics).or(line_width),
    graphql_quote_style: get_nullable_value(&mut config, "graphql.quoteStyle", &mut diagnostics).or(quote_style),
    graphql_indent_style: get_nullable_value(&mut config, "graphql.indentStyle", &mut diagnostics).or(indent_style),
    graphql_bracket_spacing: get_nullable_value(&mut config, "graphql.bracketSpacing", &mut diagnostics)
      .or(bracket_spacing),
    javascript_delimiter_spacing: get_nullable_value(&mut config, "javascript.delimiterSpacing", &mut diagnostics),
    javascript_trailing_newline: get_nullable_value(&mut config, "javascript.trailingNewline", &mut diagnostics),
    javascript_attribute_position: get_nullable_value(&mut config, "javascript.attributePosition", &mut diagnostics),
    javascript_expand: get_nullable_value(&mut config, "javascript.expand", &mut diagnostics),
    javascript_operator_linebreak: get_nullable_value(&mut config, "javascript.operatorLinebreak", &mut diagnostics),
    javascript_enabled: get_nullable_value(&mut config, "javascript.enabled", &mut diagnostics),
    javascript_indent_style: get_nullable_value(&mut config, "javascript.indentStyle", &mut diagnostics)
      .or(indent_style),
    javascript_indent_width: get_indent_width(&mut config, "javascript.indentWidth", &mut diagnostics)
      .or_else(|| get_indent_width(&mut config, "javascript.indentSize", &mut diagnostics))
      .or(indent_width),
    javascript_line_width: get_line_width(&mut config, "javascript.lineWidth", &mut diagnostics).or(line_width),
    javascript_quote_style: get_nullable_value(&mut config, "javascript.quoteStyle", &mut diagnostics).or(quote_style),
    json_delimiter_spacing: get_nullable_value(&mut config, "json.delimiterSpacing", &mut diagnostics),
    json_trailing_newline: get_nullable_value(&mut config, "json.trailingNewline", &mut diagnostics),
    json_expand: get_nullable_value(&mut config, "json.expand", &mut diagnostics),
    json_trailing_commas: get_nullable_value(&mut config, "json.trailingCommas", &mut diagnostics),
    json_bracket_spacing: get_nullable_value(&mut config, "json.bracketSpacing", &mut diagnostics).or(bracket_spacing),
    json_enabled: get_nullable_value(&mut config, "json.enabled", &mut diagnostics),
    json_indent_style: get_nullable_value(&mut config, "json.indentStyle", &mut diagnostics).or(indent_style),
    json_indent_width: get_indent_width(&mut config, "json.indentWidth", &mut diagnostics)
      .or_else(|| get_indent_width(&mut config, "json.indentSize", &mut diagnostics))
      .or(indent_width),
    json_line_width: get_line_width(&mut config, "json.lineWidth", &mut diagnostics).or(line_width),
    quote_properties: get_nullable_value(&mut config, "quoteProperties", &mut diagnostics),
    semicolons: get_nullable_value(&mut config, "semicolons", &mut diagnostics),
    arrow_parentheses: get_nullable_value(&mut config, "arrowParentheses", &mut diagnostics),
    jsx_quote_style,
    trailing_commas: get_nullable_value(&mut config, "trailingCommas", &mut diagnostics)
      .or_else(|| get_nullable_value(&mut config, "trailingComma", &mut diagnostics)),
    bracket_same_line: get_nullable_value(&mut config, "bracketSameLine", &mut diagnostics),
    javascript_bracket_spacing: get_nullable_value(&mut config, "javascript.bracketSpacing", &mut diagnostics)
      .or(bracket_spacing),
    css_css_modules: get_nullable_value(&mut config, "css.cssModules", &mut diagnostics),
    css_tailwind_directives: get_nullable_value(&mut config, "css.tailwindDirectives", &mut diagnostics),
    jsonc_enabled: get_nullable_value(&mut config, "jsonc.enabled", &mut diagnostics),
    typescript_enabled: get_nullable_value(&mut config, "typescript.enabled", &mut diagnostics),
  };

  // the values set in this plugin's config were checked above, so an invalid one left here came from the global config
  if let Some(global_line_width) = global_config.line_width
    && [
      resolved_config.css_line_width,
      resolved_config.graphql_line_width,
      resolved_config.javascript_line_width,
      resolved_config.json_line_width,
    ]
    .into_iter()
    .flatten()
    .any(|value| !is_valid_line_width(value))
  {
    diagnostics.push(ConfigurationDiagnostic {
      property_name: "lineWidth".to_string(),
      message: format!(
        "The global lineWidth of {global_line_width} is not supported by Biome, which needs a line width between {} and {}. Set a supported \"lineWidth\" in the \"biome\" config.",
        LineWidth::MIN,
        LineWidth::MAX
      ),
    });
  }
  if let Some(global_indent_width) = global_config.indent_width
    && [
      resolved_config.css_indent_width,
      resolved_config.graphql_indent_width,
      resolved_config.javascript_indent_width,
      resolved_config.json_indent_width,
    ]
    .into_iter()
    .flatten()
    .any(|value| !is_valid_indent_width(value))
  {
    diagnostics.push(ConfigurationDiagnostic {
      property_name: "indentWidth".to_string(),
      message: format!(
        "The global indentWidth of {global_indent_width} is not supported by Biome, which needs an indent width between {} and {}. Set a supported \"indentWidth\" in the \"biome\" config.",
        IndentWidth::MIN,
        IndentWidth::MAX
      ),
    });
  }

  diagnostics.extend(get_unknown_property_diagnostics(config));

  ResolveConfigurationResult {
    config: resolved_config,
    diagnostics,
  }
}

/// Gets a line width, reporting a diagnostic when Biome doesn't support it.
fn get_line_width(config: &mut ConfigKeyMap, key: &str, diagnostics: &mut Vec<ConfigurationDiagnostic>) -> Option<u16> {
  let value = get_nullable_value(config, key, diagnostics)?;
  if is_valid_line_width(value) {
    Some(value)
  } else {
    diagnostics.push(ConfigurationDiagnostic {
      property_name: key.to_string(),
      message: format!(
        "Expected a line width between {} and {}, but found {value}.",
        LineWidth::MIN,
        LineWidth::MAX
      ),
    });
    None
  }
}

/// Gets an indent width, reporting a diagnostic when Biome doesn't support it.
fn get_indent_width(
  config: &mut ConfigKeyMap,
  key: &str,
  diagnostics: &mut Vec<ConfigurationDiagnostic>,
) -> Option<u8> {
  let value = get_nullable_value(config, key, diagnostics)?;
  if is_valid_indent_width(value) {
    Some(value)
  } else {
    diagnostics.push(ConfigurationDiagnostic {
      property_name: key.to_string(),
      message: format!(
        "Expected an indent width between {} and {}, but found {value}.",
        IndentWidth::MIN,
        IndentWidth::MAX
      ),
    });
    None
  }
}

fn is_valid_line_width(value: u16) -> bool {
  LineWidth::try_from(value).is_ok()
}

fn is_valid_indent_width(value: u8) -> bool {
  IndentWidth::try_from(value).is_ok()
}
