/* Orientation and script detection (OSD) with the Tesseract C API. Compiled from the same source against libtesseract and libtesseroxide_c.
 *   capi_osd <tessdata> <image>...
 * Per image: "<file> deg=<degrees> conf=<confidence> script=<script> sconf=<script confidence>" (FAIL on failure). */
#include <allheaders.h>
#include <stdio.h>
#include <tesseract/capi.h>

int main(int argc, char **argv) {
  if (argc < 3) {
    fprintf(stderr, "usage: %s <tessdata> <image>...\n", argv[0]);
    return 2;
  }
  TessBaseAPI *api = TessBaseAPICreate();
  if (TessBaseAPIInit3(api, argv[1], "osd") != 0) {
    fprintf(stderr, "Init failed\n");
    return 1;
  }
  TessBaseAPISetPageSegMode(api, PSM_OSD_ONLY);
  int rc = 0;
  for (int i = 2; i < argc; ++i) {
    PIX *pix = pixRead(argv[i]);
    if (!pix) {
      printf("%s READFAIL\n", argv[i]);
      rc = 1;
      continue;
    }
    TessBaseAPISetImage2(api, pix);
    int deg = -1;
    float conf = 0, sconf = 0;
    const char *script = NULL;
    if (TessBaseAPIDetectOrientationScript(api, &deg, &conf, &script, &sconf)) {
      printf("%s deg=%d conf=%.2f script=%s sconf=%.2f\n", argv[i], deg, conf,
             script ? script : "(null)", sconf);
    } else {
      printf("%s FAIL\n", argv[i]);
    }
    pixDestroy(&pix);
  }
  TessBaseAPIEnd(api);
  TessBaseAPIDelete(api);
  return rc;
}
