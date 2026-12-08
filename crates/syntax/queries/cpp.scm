; Comments
(comment) @comment

; Strings and chars
(string_literal) @string
(raw_string_literal) @string
(system_lib_string) @string
(char_literal) @string
(escape_sequence) @string.escape

; Numbers
(number_literal) @number

; Preprocessor
[
  "#if"
  "#ifdef"
  "#ifndef"
  "#else"
  "#elif"
  "#endif"
  "#define"
  "#include"
  (preproc_directive)
] @keyword
(preproc_def name: (identifier) @constant)
(preproc_function_def name: (identifier) @function)

; Types
(type_identifier) @type
(primitive_type) @type
(sized_type_specifier) @type
(auto) @type
(namespace_identifier) @type

; Functions
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (field_identifier) @function))
(call_expression function: (qualified_identifier name: (identifier) @function))
(function_declarator declarator: (identifier) @function)
(function_declarator declarator: (qualified_identifier name: (identifier) @function))
(function_declarator declarator: (field_identifier) @function)
(template_function name: (identifier) @function)

; Fields/properties
(field_identifier) @property

; Constants
((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]*$"))
(enumerator name: (identifier) @constant)
(null) @constant
(true) @constant
(false) @constant
(this) @variable

; Keywords
[
  "alignas"
  "alignof"
  "break"
  "case"
  "catch"
  "class"
  "co_await"
  "co_return"
  "co_yield"
  "concept"
  "const"
  "consteval"
  "constexpr"
  "constinit"
  "continue"
  "decltype"
  "default"
  "delete"
  "do"
  "else"
  "enum"
  "explicit"
  "export"
  "extern"
  "final"
  "for"
  "friend"
  "goto"
  "if"
  "inline"
  "mutable"
  "namespace"
  "new"
  "noexcept"
  "operator"
  "override"
  "private"
  "protected"
  "public"
  "register"
  "requires"
  "return"
  "sizeof"
  "static"
  "static_assert"
  "struct"
  "switch"
  "template"
  "thread_local"
  "throw"
  "try"
  "typedef"
  "typename"
  "union"
  "using"
  "virtual"
  "volatile"
  "while"
] @keyword

; Operators / punctuation
[
  "=" "+" "-" "*" "/" "%" "!" "~" "&" "|"
  "^" "<" ">" "?" ":" "." "->" "::"
  "==" "!=" "<=" ">=" "&&" "||" "++" "--"
  "+=" "-=" "*=" "/=" "%=" "&=" "|=" "^=" "<<=" ">>="
  "<<" ">>" "<=>" ".*" "->*"
] @operator

["(" ")" "[" "]" "{" "}"] @punctuation
["," ";"] @punctuation

; Identifiers (fallback)
(identifier) @variable
