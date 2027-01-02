/* One workload of tools/bench.py, run with reference/src: see tools/bench.rs. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include "oniguruma.h"

static double
now(void)
{
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double )t.tv_sec + (double )t.tv_nsec * 1e-9;
}

/* jq's loop over all the matches of one subject */
static long
scan(regex_t* reg, const UChar* s, int len, OnigRegion* region, OnigMatchParam* mp, int* err)
{
  long n = 0;
  int start = 0;

  while (start <= len) {
    int r = onig_search_with_param(reg, s, s + len, s + start, s + len, region, 0, mp);
    if (r < 0) {
      if (r != ONIG_MISMATCH) {
        *err = r;
        return n - 1000000 * (long )r;
      }
      break;
    }
    n += 1 + region->end[0];
    start = region->end[0] == r ? region->end[0] + 1 : region->end[0];
  }
  return n;
}

int
main(int argc, char** argv)
{
  regex_t* reg;
  OnigErrorInfo einfo;
  OnigRegion* region;
  OnigMatchParam* mp;
  OnigEncoding encs[] = { ONIG_ENCODING_UTF8 };
  const UChar* pat;
  unsigned int options;
  int lines, mode, unlimited = 0, err = 0;
  FILE* f;
  long size, i, n = 0, passes = 0;
  UChar* buf;
  int* at;
  double t0, t1, seconds;

  if (argc != 6 && argc != 7) return 2;
  pat = (const UChar* )argv[1];
  options = (unsigned int )atoi(argv[2]);
  mode = argv[4][0]; /* w: the whole file, l: each line, c: compile the pattern */
  seconds = atof(argv[5]); /* or, negated, how many passes */
  if (argc == 7) {
    if (strcmp(argv[6], "unlimited") != 0) return 2;
    unlimited = 1;
  }

  onig_initialize(encs, 1);
  if (onig_new(&reg, pat, pat + strlen((const char* )pat), options, ONIG_ENCODING_UTF8,
               ONIG_SYNTAX_PERL_NG, &einfo) != ONIG_NORMAL)
    return 3;

  f = fopen(argv[3], "rb");
  if (f == 0) return 4;
  fseek(f, 0, SEEK_END);
  size = ftell(f);
  fseek(f, 0, SEEK_SET);
  buf = calloc(size + 16, 1);
  if (fread(buf, 1, size, f) != (size_t )size) return 5;
  fclose(f);

  at = malloc(sizeof(int) * (size + 2));
  lines = 0;
  at[0] = 0;
  for (i = 0; i < size; i++)
    if (buf[i] == '\n') at[++lines] = (int )i + 1;

  region = onig_region_new();
  mp = onig_new_match_param();
  if (unlimited) {
    onig_set_retry_limit_in_match_of_match_param(mp, ~0UL);
    onig_set_retry_limit_in_search_of_match_param(mp, 0);
    onig_set_match_stack_limit_size_of_match_param(mp, 0);
  }

  t0 = now();
  do {
    err = 0;
    if (mode == 'c') {
      regex_t* r;
      onig_new(&r, pat, pat + strlen((const char* )pat), options, ONIG_ENCODING_UTF8,
               ONIG_SYNTAX_PERL_NG, &einfo);
      n = onig_number_of_captures(r);
      onig_free(r);
    }
    else if (mode == 'w') {
      n = scan(reg, buf, (int )size, region, mp, &err);
    }
    else {
      n = 0;
      for (i = 0; i < lines; i++)
        n += scan(reg, buf + at[i], at[i + 1] - at[i] - 1, region, mp, &err);
    }
    passes++;
    t1 = now();
  } while (seconds < 0 ? passes < -seconds : t1 - t0 < seconds);

  printf("%.1f %ld %d\n", (t1 - t0) * 1e9 / (double )passes, n, err);
  return 0;
}
