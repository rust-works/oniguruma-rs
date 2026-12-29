/* Prints what reference/src's onig_search_with_param finds for each line on stdin, in the form
 * of tools/search_dump.rs.
 *
 * A line is: <ascii|utf8> <compile options> <search options> <retry limit in match>
 * <retry limit in search> <match stack limit> <range mode> <pattern hex|-> <subject hex|->
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "regint.h"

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

static OnigRegion* Region;
static regex_t* Reg;
static int ShowState;
static regex_t* Primer;

/* The first members of OnigMatchParam, which regexec.c has for itself. */
struct match_param_head {
  unsigned int  match_stack_limit;
  unsigned long retry_limit_in_match;
  unsigned long retry_limit_in_search;
  void*         callout_user_data;
  void*         kept_stack_p;
  int           kept_stack_n;
  int           kept_ptr_num;
};

/* What the search has left for the next one with the same parameter. */
static void
state(OnigMatchParam* mp)
{
  struct match_param_head* h = (struct match_param_head* )mp;

  if (ShowState == 0) return;
  if (h->kept_stack_p != 0) printf("#%d,%d", h->kept_stack_n, h->kept_ptr_num);
  else printf("#-");
}

static OnigMatchParam*
new_param(unsigned long retm, unsigned long rets, unsigned int stack)
{
  static const UChar str[64] = "aaaaaa";
  OnigMatchParam* mp = onig_new_match_param();

  if (Primer != 0) {
    onig_set_retry_limit_in_match_of_match_param(mp, 100000);
    onig_set_retry_limit_in_search_of_match_param(mp, 0);
    onig_set_match_stack_limit_size_of_match_param(mp, 0);
    onig_search_with_param(Primer, str, str + 6, str, str + 6, 0, ONIG_OPTION_NONE, mp);
  }
  onig_set_retry_limit_in_match_of_match_param(mp, retm);
  onig_set_retry_limit_in_search_of_match_param(mp, rets);
  onig_set_match_stack_limit_size_of_match_param(mp, stack);
  return mp;
}

/* A pattern with as many groups, that makes attempts. */
static regex_t*
new_primer(const UChar* pat, size_t len, unsigned int option, OnigEncoding enc)
{
  static const char head[] = "(?:", tail[] = ")|(?:a|[bc]d)*";
  static UChar buf[(1 << 15) + 64];
  OnigErrorInfo einfo;
  regex_t* reg;
  size_t n = 0;

  memcpy(buf, head, strlen(head)); n += strlen(head);
  memcpy(buf + n, pat, len); n += len;
  memcpy(buf + n, tail, strlen(tail)); n += strlen(tail);
  if (onig_new(&reg, buf, buf + n, option, enc, ONIG_SYNTAX_PERL_NG, &einfo) != ONIG_NORMAL)
    return 0;
  return reg;
}

static int
name_cb(const UChar* name, const UChar* name_end, int n, int* nums, regex_t* reg, void* arg)
{
  printf("!%d", onig_name_to_backref_number(reg, name, name_end, (OnigRegion* )arg));
  return 0;
}

static void
with_region(const UChar* str, const UChar* end, int start, int range, unsigned int option,
            OnigMatchParam* mp)
{
  int i, r;

  r = onig_search_with_param(Reg, str, end, str + start, str + range, Region, option, mp);
  if (r >= 0) {
    printf(" %d=", r);
    for (i = 0; i < Region->num_regs; i++)
      printf("%d,%d;", Region->beg[i], Region->end[i]);
    onig_foreach_name(Reg, name_cb, Region);
  }
  else {
    printf(" %d", r);
    if (r == ONIG_MISMATCH) {
      for (i = 0; i < Region->num_regs; i++)
        if (Region->beg[i] != -1 || Region->end[i] != -1) printf("?%d", i);
    }
  }
}

static void
one(const UChar* str, const UChar* end, int start, int range, unsigned int option,
    OnigMatchParam* mp)
{
  int r;

  with_region(str, end, start, range, option, mp);
  state(mp);

  /* jq's test mode: no region */
  r = onig_search_with_param(Reg, str, end, str + start, str + range, 0, option, mp);
  printf("/%d", r);
  state(mp);

  /* the port may go another way when it has searched before with the same parameter */
  printf("/");
  with_region(str, end, start, range, option, mp);
  state(mp);
}

/* With the argument "shared", one match parameter serves every line, as one does the searches
 * of different patterns in a caller that keeps it: what its kept stack allows carries over.
 * With "state", what is kept is printed as well, and without "shared" each start has a new one.
 * With "primed" a new one has first served a search with as many groups, and so has its stack. */
int
main(int argc, char** argv)
{
  OnigMatchParam* shared = 0;
  int primed = 0;
  static char line[1 << 17];
  static char phex[1 << 16], shex[1 << 16];
  static UChar pat[1 << 15], sub[1 << 15];
  OnigEncoding encs[] = { ONIG_ENCODING_UTF8, ONIG_ENCODING_ASCII };

  onig_initialize(encs, 2);
  Region = onig_region_new();
  for (; argc > 1; argc--) {
    if (strcmp(argv[argc - 1], "shared") == 0) shared = onig_new_match_param();
    if (strcmp(argv[argc - 1], "state") == 0) ShowState = 1;
    if (strcmp(argv[argc - 1], "primed") == 0) primed = 1;
  }

  while (fgets(line, sizeof(line), stdin) != 0) {
    char enc[8];
    unsigned int copt, sopt, stack;
    unsigned long retm, rets;
    int mode, r, start, len, step;
    size_t plen, slen;
    OnigErrorInfo einfo;
    OnigMatchParam* mp;
    UChar* str;

    if (sscanf(line, "%7s %u %u %lu %lu %u %d %65535s %65535s",
               enc, &copt, &sopt, &retm, &rets, &stack, &mode, phex, shex) != 9)
      return 2;
    plen = unhex(phex, pat);
    slen = unhex(shex, sub);

    r = onig_new(&Reg, pat, pat + plen, copt,
                 enc[0] == 'a' ? ONIG_ENCODING_ASCII : ONIG_ENCODING_UTF8,
                 ONIG_SYNTAX_PERL_NG, &einfo);
    if (r != ONIG_NORMAL) {
      printf("E\n");
      fflush(stdout);
      continue;
    }

    /* zeros after the end, as the port reads there */
    str = calloc(slen + 64, 1);
    memcpy(str, sub, slen);
    len = (int )slen;

    if (primed != 0)
      Primer = new_primer(pat, plen, copt,
                          enc[0] == 'a' ? ONIG_ENCODING_ASCII : ONIG_ENCODING_UTF8);
    if (shared != 0) {
      mp = shared;
      onig_set_retry_limit_in_match_of_match_param(mp, retm);
      onig_set_retry_limit_in_search_of_match_param(mp, rets);
      onig_set_match_stack_limit_size_of_match_param(mp, stack);
    }
    else mp = new_param(retm, rets, stack);

    printf("R");
    step = len <= 48 ? 1 : len / 16;
    for (start = 0; start <= len + 1; start += (start >= len ? 1 : step)) {
      int range = len;
      if (start > len) range = len;
      else if (mode == 1) range = start;
      else if (mode == 2) range = 0;
      else if (mode == 3) range = (start + len) / 2;
      if (ShowState != 0 && shared == 0) {
        onig_free_match_param(mp);
        mp = new_param(retm, rets, stack);
      }
      one(str, str + len, start, range, sopt, mp);
      fflush(stdout);
    }
    printf("\n");
    fflush(stdout);

    if (shared == 0) onig_free_match_param(mp);
    onig_free(Reg);
    if (Primer != 0) onig_free(Primer);
    Primer = 0;
    free(str);
  }
  return 0;
}
