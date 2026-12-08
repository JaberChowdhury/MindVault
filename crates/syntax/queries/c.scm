; Comments
(comment) @comment

; Strings and chars
(string_literal) @string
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

; Functions
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (field_identifier) @function))
(function_declarator declarator: (identifier) @function)
(function_declarator declarator: (field_identifier) @function)
(preproc_function_def name: (identifier) @function)

; Fields/properties
(field_identifier) @property

; Constants
((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]*$"))
(enumerator name: (identifier) @constant)
(null) @constant

; Keywords
[
  "break"
  "case"
  "const"
  "continue"
  "default"
  "do"
  "else"
  "enum"
  "extern"
  "for"
  "goto"
  "if"
  "inline"
  "register"
  "restrict"
  "return"
  "sizeof"
  "static"
  "struct"
  "switch"
  "typedef"
  "union"
  "volatile"
  "while"
  "_Alignas"
  "_Alignof"
  "_Atomic"
  "_Generic"
  "_Noreturn"
  "_Static_assert"
  "_Thread_local"
] @keyword

; Operators / punctuation
[
  "=" "+" "-" "*" "/" "%" "!" "~" "&" "|"
  "^" "<" ">" "?" ":" "." "->"
  "==" "!=" "<=" ">=" "&&" "||" "++" "--"
  "+=" "-=" "*=" "/=" "%=" "&=" "|=" "^=" "<<=" ">>="
  "<<" ">>"
] @operator

["(" ")" "[" "]" "{" "}"] @punctuation
["," ";"] @punctuation

; Identifiers (fallback)
(identifier) @variable
