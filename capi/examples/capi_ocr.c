/* Tesseract C API example -- compiles WITHOUT CHANGING the source against both libtesseract and libtesseroxide_c.
 *
 *   capi_ocr [--raw] [--psm N] [--words] LANG IMAGE...
 *
 * Writes "path<TAB>text" for each image (line breaks in the text become spaces). With --words,
 * the word + confidence + box are also written through ResultIterator. The image is read with Leptonica pixRead;
 * default is TessBaseAPISetImage2(Pix*), with --raw the raw buffer uses TessBaseAPISetImage.
 * Build: capi/examples/build.sh
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <allheaders.h> /* Leptonica (pkg-config lept) */
#include <tesseract/capi.h>

/* Pix -> raw buffer (8 bpp gray or 24 bpp RGB) */
static unsigned char *pix_to_raw(PIX *pix, int *w, int *h, int *bpp, int *bpl) {
  PIX *p;
  int d = pixGetDepth(pix);
  if (pixGetColormap(pix) != NULL || (d != 8 && d != 32)) {
    p = (d == 32 || pixGetColormap(pix) != NULL) ? pixConvertTo32(pix) : pixConvertTo8(pix, 0);
  } else {
    p = pixClone(pix);
  }
  *w = pixGetWidth(p);
  *h = pixGetHeight(p);
  d = pixGetDepth(p);
  *bpp = d == 32 ? 3 : 1;
  *bpl = *w * *bpp;
  unsigned char *buf = malloc((size_t)*bpl * *h);
  for (int y = 0; y < *h; y++) {
    for (int x = 0; x < *w; x++) {
      if (d == 32) {
        l_int32 r, g, b;
        pixGetRGBPixel(p, x, y, &r, &g, &b);
        unsigned char *q = buf + (size_t)y * *bpl + x * 3;
        q[0] = (unsigned char)r;
        q[1] = (unsigned char)g;
        q[2] = (unsigned char)b;
      } else {
        l_uint32 v;
        pixGetPixel(p, x, y, &v);
        buf[(size_t)y * *bpl + x] = (unsigned char)v;
      }
    }
  }
  pixDestroy(&p);
  return buf;
}

int main(int argc, char **argv) {
  int raw = 0, words = 0, psm = PSM_SINGLE_LINE, i = 1;
  for (; i < argc && argv[i][0] == '-'; i++) {
    if (!strcmp(argv[i], "--raw"))
      raw = 1;
    else if (!strcmp(argv[i], "--words"))
      words = 1;
    else if (!strcmp(argv[i], "--psm") && i + 1 < argc)
      psm = atoi(argv[++i]);
  }
  if (argc - i < 2) {
    fprintf(stderr, "usage: %s [--raw] [--psm N] [--words] LANG IMAGE...\n", argv[0]);
    return 2;
  }
  const char *lang = argv[i++];
  fprintf(stderr, "TessVersion: %s\n", TessVersion());

  TessBaseAPI *api = TessBaseAPICreate();
  if (TessBaseAPIInit3(api, NULL, lang) != 0) {
    fprintf(stderr, "Could not initialize tesseract.\n");
    TessBaseAPIDelete(api);
    return 1;
  }
  TessBaseAPISetPageSegMode(api, (TessPageSegMode)psm);
  TessBaseAPISetVariable(api, "debug_file", "/dev/null");

  int rc = 0;
  for (; i < argc; i++) {
    PIX *pix = pixRead(argv[i]);
    if (pix == NULL) {
      fprintf(stderr, "cannot read %s\n", argv[i]);
      rc = 1;
      continue;
    }
    unsigned char *buf = NULL;
    if (raw) {
      int w, h, bpp, bpl;
      buf = pix_to_raw(pix, &w, &h, &bpp, &bpl);
      TessBaseAPISetImage(api, buf, w, h, bpp, bpl);
    } else {
      TessBaseAPISetImage2(api, pix);
    }
    if (TessBaseAPIRecognize(api, NULL) != 0) {
      fprintf(stderr, "recognition failed: %s\n", argv[i]);
      rc = 1;
    }
    char *text = TessBaseAPIGetUTF8Text(api);
    if (text != NULL) {
      size_t n = strlen(text);
      while (n > 0 && (text[n - 1] == '\n' || text[n - 1] == ' '))
        text[--n] = '\0';
      for (char *c = text; *c; c++)
        if (*c == '\n')
          *c = ' ';
      printf("%s\t%s\n", argv[i], text);
      TessDeleteText(text);
    }
    if (words) {
      int *confs = TessBaseAPIAllWordConfidences(api);
      int nconf = 0;
      if (confs) {
        while (confs[nconf] != -1)
          nconf++;
        TessDeleteIntArray(confs);
      }
      printf("  mean_conf=%d words=%d\n", TessBaseAPIMeanTextConf(api), nconf);
      TessResultIterator *it = TessBaseAPIGetIterator(api);
      if (it != NULL) {
        TessPageIterator *pit = TessResultIteratorGetPageIterator(it);
        do {
          char *wtext = TessResultIteratorGetUTF8Text(it, RIL_WORD);
          if (wtext == NULL)
            break;
          int l, t, r, b;
          TessPageIteratorBoundingBox(pit, RIL_WORD, &l, &t, &r, &b);
          printf("  word '%s' conf=%.2f box=%d,%d,%d,%d lang=%s\n", wtext,
                 TessResultIteratorConfidence(it, RIL_WORD), l, t, r, b,
                 TessResultIteratorWordRecognitionLanguage(it));
          TessDeleteText(wtext);
        } while (TessResultIteratorNext(it, RIL_WORD));
        TessResultIteratorDelete(it);
      }
    }
    TessBaseAPIClear(api);
    free(buf);
    pixDestroy(&pix);
  }
  TessBaseAPIEnd(api);
  TessBaseAPIDelete(api);
  return rc;
}
