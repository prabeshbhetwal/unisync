package org.unisync.android.ui.components

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import org.unisync.android.ui.theme.CodeTokens

private val KEYWORDS = setOf(
    "fn", "let", "mut", "pub", "use", "mod", "impl", "struct", "enum", "trait", "match", "async", "await",
    "const", "static", "return", "if", "else", "for", "while", "loop", "break", "continue", "in", "as",
    "function", "var", "class", "interface", "import", "export", "from", "new", "this", "self", "true", "false",
    "null", "undefined", "def", "lambda", "try", "catch", "finally", "throw", "val", "when", "object", "fun",
    "package", "override", "private", "public", "void", "int", "String", "None", "True", "False", "type", "where"
)

private val TOKEN_REGEX = Regex(
    "(//[^\\n]*|#[^\\n]*)" + // 1 comment
        "|(\"(?:\\\\.|[^\"\\\\])*\"|'(?:\\\\.|[^'\\\\])*')" + // 2 string
        "|(\\b\\d+(?:\\.\\d+)?\\b)" + // 3 number
        "|(\\b[A-Za-z_][A-Za-z0-9_]*\\b)" + // 4 identifier
        "|([{}()\\[\\];,.:<>=+\\-*/&|!?])" // 5 punctuation
)

/**
 * Tiny, dependency-free highlighter that maps scopes onto the 8 design roles only
 * (`code.fg/comment/keyword/string/number/function/punctuation`) — DESIGN.md §3.5.
 */
fun highlightCode(source: String, tokens: CodeTokens): AnnotatedString = buildAnnotatedString {
    var cursor = 0
    for (m in TOKEN_REGEX.findAll(source)) {
        if (m.range.first > cursor) {
            withStyle(SpanStyle(color = tokens.fg)) { append(source.substring(cursor, m.range.first)) }
        }
        val text = m.value
        val color = when {
            m.groups[1] != null -> tokens.comment
            m.groups[2] != null -> tokens.string
            m.groups[3] != null -> tokens.number
            m.groups[4] != null -> when {
                text in KEYWORDS -> tokens.keyword
                source.getOrNull(m.range.last + 1) == '(' -> tokens.function
                else -> tokens.fg
            }
            else -> tokens.punctuation
        }
        withStyle(SpanStyle(color = color)) { append(text) }
        cursor = m.range.last + 1
    }
    if (cursor < source.length) {
        withStyle(SpanStyle(color = tokens.fg)) { append(source.substring(cursor)) }
    }
}
