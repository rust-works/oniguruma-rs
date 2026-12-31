/* Prints what reference/src answers to each line on stdin, for tests/golden.txt.
 *
 * A line is: <compile options> <parse depth limit, 0 for the default> <pattern hex|-> <subject hex|->
 * An answer is "E<code>:<message hex>" for a pattern that is refused, or
 * "N<captures>[!<name hex>:<group>[,<group>]...]..." and then, for a search from each start,
 * the error code (-1 is no match) or "<begin>,<end>;" for the match and each group.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "regint.h"

#define RETRY_LIMIT 10000

static size_t
unhex(const char* h, UChar* out)
{
  size_t n = 0;
  if (h[0] == '-') return 0;
  for (; h[0] != 0 && h[1] != 0; h += 2) {
    unsigned int v;
    sscanf(h, "%2x", &v);
    out[n++] = (UChar )v;
  }
  return n;
}

static void
hex(const UChar* s, int n)
{
  int i;
  for (i = 0; i < n; i++) printf("%02x", s[i]);
}

static int
name_cb(const UChar* name, const UChar* name_end, int n, int* nums, regex_t* reg, void* arg)
{
  int i;
  printf("!");
  hex(name, (int )(name_end - name));
  for (i = 0; i < n; i++) printf("%c%d", i == 0 ? ':' : ',', nums[i]);
  return 0;
}

int
main(void)
{
  static char line[1 << 17], phex[1 << 16], shex[1 << 16];
  static UChar pat[1 << 15], sub[1 << 15];
  OnigEncoding encs[] = { ONIG_ENCODING_UTF8 };
  OnigRegion* region;

  onig_initialize(encs, 1);
  region = onig_region_new();
  while (fgets(line, sizeof(line), stdin) != 0) {
    unsigned int option, depth;
    size_t plen, slen, start;
    OnigErrorInfo einfo;
    OnigMatchParam* mp;
    regex_t* reg;
    UChar* str;
    int r, i;

    if (sscanf(line, "%u %u %65535s %65535s", &option, &depth, phex, shex) != 4) return 2;
    plen = unhex(phex, pat);
    slen = unhex(shex, sub);

    onig_set_parse_depth_limit(depth);
    r = onig_new(&reg, pat, pat + plen, option, ONIG_ENCODING_UTF8, ONIG_SYNTAX_PERL_NG, &einfo);
    if (r != ONIG_NORMAL) {
      UChar msg[ONIG_MAX_ERROR_MESSAGE_LEN];
      int n = onig_error_code_to_str(msg, r, &einfo);
      printf("E%d:", r);
      hex(msg, n);
      printf("\n");
      fflush(stdout);
      continue;
    }
    printf("N%d", onig_number_of_captures(reg));
    onig_foreach_name(reg, name_cb, 0);

    /* zeros after the end, as the port reads there */
    str = calloc(slen + 64, 1);
    memcpy(str, sub, slen);
    mp = onig_new_match_param();
    onig_initialize_match_param(mp);
    onig_set_retry_limit_in_match_of_match_param(mp, RETRY_LIMIT);
    for (start = 0; start <= slen; start++) {
      r = onig_search_with_param(reg, str, str + slen, str + start, str + slen, region,
                                 ONIG_OPTION_NONE, mp);
      printf(" ");
      if (r < 0) printf("%d", r);
      else for (i = 0; i < region->num_regs; i++) printf("%d,%d;", region->beg[i], region->end[i]);
    }
    printf("\n");
    fflush(stdout);
    onig_free_match_param(mp);
    onig_free(reg);
    free(str);
  }
  return 0;
}
