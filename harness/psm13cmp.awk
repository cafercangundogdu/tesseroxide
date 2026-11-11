# PSM 13 text comparison (shared by harness/verify.sh and docker/ref_suite.sh).
#
# Input: two-column lines (via paste): <image path>\t<rust text>\t<path>\t<tesseract text>
# Output: for each non-matching line "   DIFF ..." to stderr, at the end "matched/total" to stdout.
#
# Whitespace normalization must be IDENTICAL on both sides:
#   - harness tools write END-OF-LINE whitespace differently (tessocr leaves an extra space),
#   - PSM 13 text may carry whitespace at the START of the line (indentation; e.g. `preserve_interword_spaces`).
# If these two crops are not done symmetrically, "DIFF" is reported even though both engines produce identical text
# (fast/tur corpus tur039 on Linux was an example of this). Unnormalized, byte-by-byte comparison
# is done in scripts/cli_compare.sh; there the text must be identical in raw form.
{
  a = $2;
  b = $4;
  gsub(/ +/, " ", a);
  gsub(/ +/, " ", b);
  sub(/^ /, "", a);
  sub(/^ /, "", b);
  sub(/ $/, "", a);
  sub(/ $/, "", b);
  if (a == b) s++;
  else print "   DIFF " $1 ": [" a "] <> [" b "]" > "/dev/stderr";
}
END { print s + 0 "/" NR }
