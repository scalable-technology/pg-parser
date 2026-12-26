-- M2e-10: json_format_clause's action rejects an ENCODING other than utf8, utf16, utf32.
SELECT json_array(1 FORMAT JSON ENCODING latin1)
