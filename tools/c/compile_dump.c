/* Prints what reference/src's onig_compile makes of each pattern on stdin, in the form of
 * tools/compile_dump.rs.
 *
 * A line is: <encoding: ascii|utf8> <options> <parse depth limit> <pattern in hex, or ->
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "regint.h"

static void
hex(const UChar* s, const UChar* end)
{
  if (s == end) putchar('-');
  for (; s < end; s++) printf("%02x", *s);
}

static void
bits(BitSetRef bs)
{
  int i;
  printf(" ");
  for (i = 0; i < (int )(SINGLE_BYTE_SIZE / BITS_IN_ROOM); i++)
    printf("%08x", (unsigned int )bs[i]);
}

static void
mb(void* p)
{
  OnigCodePoint* c = (OnigCodePoint* )p;
  OnigCodePoint k;
  printf(" %u", c[0]);
  for (k = 1; k <= c[0] * 2; k++) printf(",%x", c[k]);
}

static void
str(const UChar* s, int mb_len, int n)
{
  printf("str %d %d ", mb_len, n);
  hex(s, s + mb_len * n);
}

static void
backs(const Operation* p)
{
  int i;
  int num = p->backref_general.num;

  printf(" ");
  for (i = 0; i < num; i++)
    printf("%s%d", i ? "," : "",
           num == 1 ? p->backref_general.n1 : p->backref_general.ns[i]);
}

static void
op(int code, const Operation* p)
{
#define SIMPLE(c, name) case c: printf(name); break;
  switch (code) {
  SIMPLE(OP_FINISH, "finish")
  SIMPLE(OP_END, "end")
  case OP_STR_1: str(p->exact.s, 1, 1); break;
  case OP_STR_2: str(p->exact.s, 1, 2); break;
  case OP_STR_3: str(p->exact.s, 1, 3); break;
  case OP_STR_4: str(p->exact.s, 1, 4); break;
  case OP_STR_5: str(p->exact.s, 1, 5); break;
  case OP_STR_N: str(p->exact_n.s, 1, p->exact_n.n); break;
  case OP_STR_MB2N1: str(p->exact.s, 2, 1); break;
  case OP_STR_MB2N2: str(p->exact.s, 2, 2); break;
  case OP_STR_MB2N3: str(p->exact.s, 2, 3); break;
  case OP_STR_MB2N: str(p->exact_n.s, 2, p->exact_n.n); break;
  case OP_STR_MB3N: str(p->exact_n.s, 3, p->exact_n.n); break;
  case OP_STR_MBN: str(p->exact_len_n.s, p->exact_len_n.len, p->exact_len_n.n); break;
  case OP_CCLASS: printf("cc"); bits(p->cclass.bsp); break;
  case OP_CCLASS_NOT: printf("cc-not"); bits(p->cclass.bsp); break;
  case OP_CCLASS_MB: printf("cc-mb"); mb(p->cclass_mb.mb); break;
  case OP_CCLASS_MB_NOT: printf("cc-mb-not"); mb(p->cclass_mb.mb); break;
  case OP_CCLASS_MIX: printf("cc-mix"); bits(p->cclass_mix.bsp); mb(p->cclass_mix.mb); break;
  case OP_CCLASS_MIX_NOT:
    printf("cc-mix-not"); bits(p->cclass_mix.bsp); mb(p->cclass_mix.mb); break;
  SIMPLE(OP_ANYCHAR, "any")
  SIMPLE(OP_ANYCHAR_ML, "any-ml")
  SIMPLE(OP_ANYCHAR_STAR, "any-star")
  SIMPLE(OP_ANYCHAR_ML_STAR, "any-ml-star")
  case OP_ANYCHAR_STAR_PEEK_NEXT:
    printf("any-star-peek %u", p->anychar_star_peek_next.c); break;
  case OP_ANYCHAR_ML_STAR_PEEK_NEXT:
    printf("any-ml-star-peek %u", p->anychar_star_peek_next.c); break;
  SIMPLE(OP_WORD, "word")
  SIMPLE(OP_WORD_ASCII, "word-ascii")
  SIMPLE(OP_NO_WORD, "no-word")
  SIMPLE(OP_NO_WORD_ASCII, "no-word-ascii")
  case OP_WORD_BOUNDARY: printf("wb %d", p->word_boundary.mode != 0); break;
  case OP_NO_WORD_BOUNDARY: printf("nwb %d", p->word_boundary.mode != 0); break;
  case OP_WORD_BEGIN: printf("word-begin %d", p->word_boundary.mode != 0); break;
  case OP_WORD_END: printf("word-end %d", p->word_boundary.mode != 0); break;
  case OP_TEXT_SEGMENT_BOUNDARY:
    printf("segment %d %d", p->text_segment_boundary.type,
           p->text_segment_boundary.not != 0);
    break;
  SIMPLE(OP_BEGIN_BUF, "begin-buf")
  SIMPLE(OP_END_BUF, "end-buf")
  SIMPLE(OP_BEGIN_LINE, "begin-line")
  SIMPLE(OP_END_LINE, "end-line")
  SIMPLE(OP_SEMI_END_BUF, "semi-end-buf")
  case OP_CHECK_POSITION: printf("check-position %d", p->check_position.type); break;
  SIMPLE(OP_BACKREF1, "br1")
  SIMPLE(OP_BACKREF2, "br2")
  case OP_BACKREF_N: printf("br-n %d", p->backref_n.n1); break;
  case OP_BACKREF_N_IC: printf("br-n-ic %d", p->backref_n.n1); break;
  case OP_BACKREF_MULTI: printf("br-multi"); backs(p); break;
  case OP_BACKREF_MULTI_IC: printf("br-multi-ic"); backs(p); break;
  case OP_BACKREF_WITH_LEVEL:
    printf("br-level %d", p->backref_general.nest_level); backs(p); break;
  case OP_BACKREF_WITH_LEVEL_IC:
    printf("br-level-ic %d", p->backref_general.nest_level); backs(p); break;
  case OP_BACKREF_CHECK: printf("br-check"); backs(p); break;
  case OP_BACKREF_CHECK_WITH_LEVEL:
    printf("br-check-level %d", p->backref_general.nest_level); backs(p); break;
  case OP_MEM_START: printf("mem-start %d", p->memory_start.num); break;
  case OP_MEM_START_PUSH: printf("mem-start-push %d", p->memory_start.num); break;
  case OP_MEM_END_PUSH: printf("mem-end-push %d", p->memory_end.num); break;
  case OP_MEM_END_PUSH_REC: printf("mem-end-push-rec %d", p->memory_end.num); break;
  case OP_MEM_END: printf("mem-end %d", p->memory_end.num); break;
  case OP_MEM_END_REC: printf("mem-end-rec %d", p->memory_end.num); break;
  SIMPLE(OP_FAIL, "fail")
  case OP_JUMP: printf("jump %d", p->jump.addr); break;
  case OP_PUSH: printf("push %d", p->push.addr); break;
  case OP_PUSH_SUPER: printf("push-super %d", p->push.addr); break;
  SIMPLE(OP_POP, "pop")
  case OP_POP_TO_MARK: printf("pop-to-mark %d", p->pop_to_mark.id); break;
  case OP_PUSH_OR_JUMP_EXACT1:
    printf("push-or-jump %d %u", p->push_or_jump_exact1.addr, p->push_or_jump_exact1.c);
    break;
  case OP_PUSH_IF_PEEK_NEXT:
    printf("push-if-peek %d %u", p->push_if_peek_next.addr, p->push_if_peek_next.c);
    break;
  case OP_REPEAT: printf("repeat %d %d", p->repeat.id, p->repeat.addr); break;
  case OP_REPEAT_NG: printf("repeat-ng %d %d", p->repeat.id, p->repeat.addr); break;
  case OP_REPEAT_INC: printf("repeat-inc %d", p->repeat_inc.id); break;
  case OP_REPEAT_INC_NG: printf("repeat-inc-ng %d", p->repeat_inc.id); break;
  case OP_EMPTY_CHECK_START: printf("empty-start %d", p->empty_check_start.mem); break;
  case OP_EMPTY_CHECK_END: printf("empty-end %d", p->empty_check_end.mem); break;
  case OP_EMPTY_CHECK_END_MEMST:
    printf("empty-end-memst %d %u", p->empty_check_end.mem,
           p->empty_check_end.empty_status_mem);
    break;
  case OP_EMPTY_CHECK_END_MEMST_PUSH:
    printf("empty-end-memst-push %d %u", p->empty_check_end.mem,
           p->empty_check_end.empty_status_mem);
    break;
  case OP_MOVE: printf("move %d", p->move.n); break;
  case OP_STEP_BACK_START:
    printf("step-back-start %u %u %d", p->step_back_start.initial,
           p->step_back_start.remaining, p->step_back_start.addr);
    break;
  SIMPLE(OP_STEP_BACK_NEXT, "step-back-next")
  case OP_CUT_TO_MARK:
    printf("cut-to-mark %d %d", p->cut_to_mark.id, p->cut_to_mark.restore_pos != 0); break;
  case OP_MARK: printf("mark %d %d", p->mark.id, p->mark.save_pos != 0); break;
  case OP_SAVE_VAL: printf("save-val %d %d", p->save_val.type, p->save_val.id); break;
  case OP_UPDATE_VAR:
    printf("update-var %d %d %d", p->update_var.type, p->update_var.id,
           p->update_var.clear != 0);
    break;
  case OP_CALL: printf("call %d", p->call.addr); break;
  SIMPLE(OP_RETURN, "return")
  case OP_CALLOUT_CONTENTS: printf("callout-contents %d", p->callout_contents.num); break;
  case OP_CALLOUT_NAME:
    printf("callout-name %d %d", p->callout_name.num, p->callout_name.id); break;
  default: printf("? %d", code); break;
  }
}

static int
print_name(const UChar* name, const UChar* name_end, int num, int* groups, regex_t* reg,
           void* arg)
{
  int i;

  (void )reg;
  (void )arg;
  printf(" ");
  hex(name, name_end);
  printf("=");
  for (i = 0; i < num; i++) printf("%s%d", i ? "," : "", groups[i]);
  return 0;
}

static void
run(OnigEncoding enc, unsigned int options, const UChar* pattern, const UChar* pattern_end)
{
  static UChar msg[ONIG_MAX_ERROR_MESSAGE_LEN];
  OnigErrorInfo einfo;
  regex_t* reg;
  unsigned int i;
  int r, len;

  reg = (regex_t* )calloc(1, sizeof(regex_t));
  r = onig_reg_init(reg, options, ONIGENC_CASE_FOLD_DEFAULT, enc, ONIG_SYNTAX_PERL_NG);
  if (r != 0) {
    printf("R %d\n", r);
    free(reg);
    return;
  }

  memset(&einfo, 0, sizeof(einfo));
  r = onig_compile(reg, pattern, pattern_end, &einfo);
  if (r != 0) {
    len = onig_error_code_to_str(msg, r, &einfo);
    printf("E %d par=", r);
    if (einfo.par == NULL || einfo.par_end < einfo.par) printf("-");
    else hex(einfo.par, einfo.par_end);
    printf(" msg=");
    hex(msg, msg + len);
    printf("\n");
    onig_free(reg);
    return;
  }

  printf("T mem=%d/%d rep=%d empty=%d call=%d hist=%u push=%u/%u pop=%d opt=%u cf=%u",
         reg->num_mem, onig_number_of_captures(reg), reg->num_repeat, reg->num_empty_check,
         reg->num_call, reg->capture_history, reg->push_mem_start, reg->push_mem_end,
         reg->stack_pop_level, reg->options, reg->case_fold_flag);
  printf(" optimize=%d threshold=%d anchor=%d anc=%u,%u sub=%d exact=", reg->optimize,
         reg->threshold_len, reg->anchor, reg->anc_dist_min, reg->anc_dist_max,
         reg->sub_anchor);
  if (reg->exact == NULL) printf("-");
  else hex(reg->exact, reg->exact_end);
  printf(" map=");
  for (i = 0; i < CHAR_MAP_SIZE; i++) printf("%02x", reg->map[i]);
  printf(" off=%d dist=%u,%u names:", reg->map_offset, reg->dist_min, reg->dist_max);
  onig_foreach_name(reg, print_name, NULL);

  printf(" callouts:");
  if (reg->extp != NULL) {
    int k;
    for (k = 0; k < reg->extp->callout_num; k++) {
      CalloutListEntry* e = reg->extp->callout_list + k;
      printf(" %d/%d/%d", e->of, e->type, e->name_id);
      if (e->tag_start != NULL) {
        printf("/");
        hex(e->tag_start, e->tag_end);
      }
    }
  }

  printf(" ranges:");
  for (i = 0; i < (unsigned int )reg->num_repeat; i++) {
    RepeatRange* p = reg->repeat_range + i;
    printf(" %d,%d,%d", p->lower, p->upper, (int )(p->u.pcode - reg->ops));
  }

  printf(" ops:");
  for (i = 0; i < reg->ops_used; i++) {
    printf(" (");
#ifdef USE_DIRECT_THREADED_CODE
    op(reg->ocs[i], reg->ops + i);
#else
    op(reg->ops[i].opcode, reg->ops + i);
#endif
    printf(")");
  }
  printf("\n");
  onig_free(reg);
}

static int
digit(int c)
{
  return c <= '9' ? c - '0' : c - 'a' + 10;
}

int
main(void)
{
  static char line[1 << 20];
  static char hexpat[1 << 20];
  OnigEncoding encs[2];
  char encname[16];
  unsigned int options, depth;

  encs[0] = ONIG_ENCODING_UTF8;
  encs[1] = ONIG_ENCODING_ASCII;
  onig_initialize(encs, 2);

  while (fgets(line, sizeof(line), stdin) != NULL) {
    UChar* pattern;
    size_t len = 0, i;

    if (sscanf(line, "%15s %u %u %s", encname, &options, &depth, hexpat) != 4) continue;
    if (strcmp(hexpat, "-") != 0) len = strlen(hexpat) / 2;
    /* An exact allocation, with a terminator as C callers usually have. */
    pattern = (UChar* )calloc(len + 1, 1);
    for (i = 0; i < len; i++)
      pattern[i] = (UChar )(digit(hexpat[2 * i]) * 16 + digit(hexpat[2 * i + 1]));

    onig_set_parse_depth_limit(depth);
    run(strcmp(encname, "ascii") == 0 ? ONIG_ENCODING_ASCII : ONIG_ENCODING_UTF8, options,
        pattern, pattern + len);
    free(pattern);
    fflush(stdout);
  }
  return 0;
}
