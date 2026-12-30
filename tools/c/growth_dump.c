/* The C side of tools/growth_diff.py: see tools/growth_dump.rs. A text for which a search needs more than
   MOST backtracks is left out, and those after it, each with a "-": the port may take as long. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef __APPLE__
#include <libproc.h>
#include <sys/resource.h>
#include <unistd.h>
#endif

#include "oniguruma.h"

#define MOST 30000000
#define LONG 100000000

static unsigned long
nanoseconds(void)
{
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (unsigned long )t.tv_sec * 1000000000 + (unsigned long )t.tv_nsec;
}

static unsigned long
now(void)
{
#ifdef __APPLE__
  struct rusage_info_v4 r;
  if (proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t* )&r) != 0) abort();
  return r.ri_instructions;
#else
  return nanoseconds();
#endif
}

static int
unhex(const char* h, UChar* to)
{
  int n = 0;
  unsigned int c;
  for (; sscanf(h, "%2x", &c) == 1; h += 2) {
    to[n++] = (UChar )c;
    if (h[1] == 0) break;
  }
  return n;
}

/* as in tools/bench.c, or 0 in *ok if there are too many backtracks */
static long
scan(regex_t* reg, const UChar* s, int len, OnigRegion* region, OnigMatchParam* mp, int* ok)
{
  long n = 0;
  int start = 0;

  while (start <= len) {
    int r = onig_search_with_param(reg, s, s + len, s + start, s + len, region, 0, mp);
    if (r == ONIGERR_RETRY_LIMIT_IN_SEARCH_OVER) *ok = 0;
    if (r < 0) {
      if (r != ONIG_MISMATCH) return n - 1000000 * (long )r;
      break;
    }
    n += 1 + region->end[0];
    start = region->end[0] == region->beg[0] ? region->end[0] + 1 : region->end[0];
  }
  return n;
}

int
main(void)
{
  static char line[1 << 20];
  static UChar buf[1 << 19];
  OnigEncoding encs[] = { ONIG_ENCODING_UTF8 };
  OnigRegion* region = onig_region_new();

  onig_initialize(encs, 1);
  while (fgets(line, sizeof line, stdin) != 0) {
    regex_t* reg;
    OnigErrorInfo einfo;
    unsigned int options = (unsigned int )atol(strtok(line, " \n"));
    unsigned long limit = strtoul(strtok(0, " \n"), 0, 10);
    int len = unhex(strtok(0, " \n"), buf);
    char* text;

    if (onig_new(&reg, buf, buf + len, options, ONIG_ENCODING_UTF8, ONIG_SYNTAX_PERL_NG,
                 &einfo) != ONIG_NORMAL) {
      puts("E");
      continue;
    }
    while ((text = strtok(0, " \n")) != 0) {
      OnigMatchParam* mp = onig_new_match_param();
      unsigned long t0 = nanoseconds(), first = 0, later = ~0ul;
      long n = 0;
      int ok = 1, i;

      onig_set_retry_limit_in_match_of_match_param(mp, limit);
      onig_set_retry_limit_in_search_of_match_param(mp, MOST);
      len = unhex(text, buf);
      for (i = 0; i < 3 && ok; i++) {
        unsigned long from = now(), used;
        n = scan(reg, buf, len, region, mp, &ok);
        used = now() - from;
        if (i == 0) first = used;
        else if (used < later) later = used;
        /* the second one in any case */
        if (i > 0 && nanoseconds() - t0 > LONG) break;
      }
      onig_free_match_param(mp);
      if (ok) printf("%ld:%lu:%lu ", n, first, later);
      if (! ok || nanoseconds() - t0 > LONG) {
        /* a "+" for those left out only as this one took long */
        if (! ok) fputs("- ", stdout);
        while (strtok(0, " \n") != 0) fputs(ok ? "+ " : "- ", stdout);
        break;
      }
    }
    putchar('\n');
    fflush(stdout);
    onig_free(reg);
  }
  return 0;
}
