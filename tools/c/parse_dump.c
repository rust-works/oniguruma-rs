/* Prints what reference/src's onig_parse_tree makes of each pattern on stdin, in the form of
 * tools/parse_dump.rs.
 *
 * A line is: <encoding: ascii|utf8> <options> <parse depth limit> <pattern in hex, or ->
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "regparse.h"

static void
hex(const UChar* s, const UChar* end)
{
  if (s == end) putchar('-');
  for (; s < end; s++) printf("%02x", *s);
}

static void node(Node* n);

static void
opt(Node* n)
{
  if (n == NULL) printf("-");
  else node(n);
}

static void
node(Node* n)
{
  int i;

  switch (ND_TYPE(n)) {
  case ND_STRING:
    printf("(str %d %u ", ND_STATUS(n), STR_(n)->flag);
    hex(STR_(n)->s, STR_(n)->end);
    printf(")");
    break;

  case ND_CCLASS:
    {
      CClassNode* cc = CCLASS_(n);
      printf("(cc %d %u ", ND_STATUS(n), cc->flags);
      for (i = 0; i < (int )(SINGLE_BYTE_SIZE / BITS_IN_ROOM); i++)
        printf("%08x", (unsigned int )cc->bs[i]);
      printf(" ");
      if (cc->mbuf == NULL) printf("-");
      else {
        OnigCodePoint* p = (OnigCodePoint* )cc->mbuf->p;
        OnigCodePoint count = p[0];
        OnigCodePoint k;
        printf("%u", count);
        for (k = 1; k <= count * 2; k++) printf(",%x", p[k]);
      }
      printf(")");
    }
    break;

  case ND_CTYPE:
    printf("(ctype %d %d %d %d)", ND_STATUS(n), CTYPE_(n)->ctype, CTYPE_(n)->not != 0,
           CTYPE_(n)->ascii_mode != 0);
    break;

  case ND_BACKREF:
    {
      int* backs = BACKREFS_P(BACKREF_(n));
      printf("(br %d %d ", ND_STATUS(n), BACKREF_(n)->nest_level);
      for (i = 0; i < BACKREF_(n)->back_num; i++) printf("%s%d", i ? "," : "", backs[i]);
      printf(")");
    }
    break;

  case ND_QUANT:
    {
      QuantNode* q = QUANT_(n);
      printf("(quant %d %d %d %d %d %d ", ND_STATUS(n), q->lower, q->upper, q->greedy != 0,
             q->emptiness, q->include_referred);
      opt(ND_BODY(n));
      printf(")");
    }
    break;

  case ND_BAG:
    {
      BagNode* b = BAG_(n);
      printf("(bag %d ", ND_STATUS(n));
      switch (b->type) {
      case BAG_MEMORY:
        printf("mem %d %d %d %d ", b->m.regnum, b->m.called_addr, b->m.entry_count,
               b->m.called_state);
        break;
      case BAG_OPTION:
        printf("opt %u ", b->o.options);
        break;
      case BAG_STOP_BACKTRACK:
        printf("stop ");
        break;
      case BAG_IF_ELSE:
        printf("if ");
        opt(b->te.Then);
        printf(" ");
        opt(b->te.Else);
        printf(" ");
        break;
      }
      opt(ND_BODY(n));
      printf(")");
    }
    break;

  case ND_ANCHOR:
    printf("(anchor %d %d %u %u %d ", ND_STATUS(n), ANCHOR_(n)->type, ANCHOR_(n)->char_min_len,
           ANCHOR_(n)->char_max_len, ANCHOR_(n)->ascii_mode != 0);
    opt(ND_BODY(n));
    printf(")");
    break;

  case ND_LIST:
  case ND_ALT:
    printf(ND_TYPE(n) == ND_LIST ? "(list" : "(alt");
    for (; n != NULL; n = ND_CDR(n)) {
      printf(" %d:", ND_STATUS(n));
      node(ND_CAR(n));
    }
    printf(")");
    break;

  case ND_CALL:
    printf("(call %d %d %d ", ND_STATUS(n), CALL_(n)->by_number != 0, CALL_(n)->called_gnum);
    hex(CALL_(n)->name, CALL_(n)->name_end);
    printf(" %d)", CALL_(n)->entry_count);
    break;

  case ND_GIMMICK:
    printf("(gim %d %d %d %d %d)", ND_STATUS(n), GIMMICK_(n)->type,
           GIMMICK_(n)->type == GIMMICK_FAIL ? 0 : GIMMICK_(n)->detail_type,
           GIMMICK_(n)->type == GIMMICK_CALLOUT ? GIMMICK_(n)->num : 0,
           GIMMICK_(n)->type == GIMMICK_FAIL ? 0 : GIMMICK_(n)->id);
    break;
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
callouts(regex_t* reg)
{
  int i, j;
  RegexExt* ext = reg->extp;

  if (ext == NULL) return;

  for (i = 0; i < ext->callout_num; i++) {
    CalloutListEntry* e = ext->callout_list + i;
    printf(" [%d %d %d %d %d ", e->of, e->in, e->name_id, e->type, e->flag);
    if (e->tag_start == NULL) printf("-");
    else hex(e->tag_start, e->tag_end);
    if (e->of == ONIG_CALLOUT_OF_CONTENTS) {
      printf(" ");
      hex(e->u.content.start, e->u.content.end);
    }
    else {
      printf(" %d %d", e->u.arg.num, e->u.arg.passed_num);
      for (j = 0; j < e->u.arg.num; j++) {
        unsigned int t = e->u.arg.types[j];
        OnigValue* v = &e->u.arg.vals[j];
        printf(" %u:", t);
        if (t == ONIG_TYPE_LONG) printf("%ld", v->l);
        else if (t == ONIG_TYPE_CHAR) printf("%x", v->c);
        else if (t == ONIG_TYPE_TAG) printf("%d", v->tag);
        else if (t == ONIG_TYPE_STRING) {
          /* The end can lie past the copy: print the text up to its terminator. */
          UChar* p = v->s.start;
          while (p < v->s.end && *p != 0) p++;
          hex(v->s.start, p);
          printf("/%d", (int )(v->s.end - v->s.start));
        }
        else printf("?");
      }
    }
    printf("]");
  }
}

static void
run(OnigEncoding enc, unsigned int options, const UChar* pattern, const UChar* pattern_end)
{
  regex_t* reg;
  ParseEnv env;
  Node* root = NULL;
  int r;

  reg = (regex_t* )calloc(1, sizeof(regex_t));
  r = onig_reg_init(reg, options, ONIGENC_CASE_FOLD_DEFAULT, enc, ONIG_SYNTAX_PERL_NG);
  if (r != 0) {
    printf("R %d\n", r);
    return;
  }

  memset(&env, 0, sizeof(env));
  r = onig_parse_tree(&root, pattern, pattern_end, reg, &env);
  if (r != 0) {
    static UChar msg[ONIG_MAX_ERROR_MESSAGE_LEN];
    OnigErrorInfo einfo;
    int len;

    einfo.enc = enc;
    einfo.par = env.error;
    einfo.par_end = env.error_end;
    len = onig_error_code_to_str(msg, r, &einfo);
    printf("E %d par=", r);
    if (env.error == NULL || env.error_end < env.error) printf("-");
    else hex(env.error, env.error_end);
    printf(" msg=");
    hex(msg, msg + len);
    printf("\n");
    return; /* the partial tree is leaked */
  }

  printf("T opts=%u cf=%u ro=%u rcf=%u hist=%u mem=%d/%d named=%d call=%d br=%d keep=%d "
         "id=%d flags=%u names:", env.options, env.case_fold_flag, reg->options,
         reg->case_fold_flag, env.cap_history, env.num_mem, reg->num_mem, env.num_named,
         env.num_call, env.backref_num, env.keep_num, env.id_num, env.flags);
  onig_foreach_name(reg, print_name, NULL);
  printf(" callouts:");
  callouts(reg);
  printf(" tree:");
  node(root);
  printf("\n");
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
    fflush(stdout);
  }
  return 0;
}
