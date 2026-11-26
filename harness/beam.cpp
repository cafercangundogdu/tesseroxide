// beam <traineddata> <lang> <out_prefix> <img...>
// For each line: writes .out (softmax), .beam (dictionary-free + dictionary beam results, words); measures times.
#include "lstmrecognizer.h"
#include "recodebeam.h"
#include "tessdatamanager.h"
#include "imagedata.h"
#include "networkio.h"
#include "pageres.h"
#include "dict.h"
#include "params.h"
#include <allheaders.h>
#include <chrono>
#include <cstdio>
#include <algorithm>
using namespace tesseract;
using clk = std::chrono::steady_clock;
struct Acc : LSTMRecognizer {
  using LSTMRecognizer::dict_;
};
static void dump(FILE *f, const char *tag, RecodeBeamSearch &s, const UNICHARSET &u) {
  std::vector<int> labels, xs;
  s.ExtractBestPathAsLabels(&labels, &xs);
  fprintf(f, "%s.labels", tag);
  for (int l : labels)
    fprintf(f, " %d", l);
  fprintf(f, "\n");
  fprintf(f, "%s.lx", tag);
  for (int x : xs)
    fprintf(f, " %d", x);
  fprintf(f, "\n");
  std::vector<int> ids;
  std::vector<float> certs, ratings;
  std::vector<int> xc;
  s.ExtractBestPathAsUnicharIds(false, &u, &ids, &certs, &ratings, &xc);
  fprintf(f, "%s.ids", tag);
  for (int i : ids)
    fprintf(f, " %d", i);
  fprintf(f, "\n");
  fprintf(f, "%s.certs", tag);
  for (float c : certs)
    fprintf(f, " %.9g", c);
  fprintf(f, "\n");
  fprintf(f, "%s.ratings", tag);
  for (float c : ratings)
    fprintf(f, " %.9g", c);
  fprintf(f, "\n");
  fprintf(f, "%s.xcoords", tag);
  for (int x : xc)
    fprintf(f, " %d", x);
  fprintf(f, "\n");
}
int main(int argc, char **argv) {
  TessdataManager mgr;
  if (!mgr.Init(argv[1]))
    return 1;
  Acc rec;
  ParamsVectors pv;
  if (!rec.Load(&pv, argv[2], &mgr)) {
    puts("load fail");
    return 1;
  }
  printf("dict=%p simple=%d\n", (void *)rec.dict_, rec.SimpleTextOutput());
  const double kDictRatio = 2.25, kCertOffset = -0.085;
  const float worst = -25.0f / 7.0f;
  double t_nd = 0, t_d = 0;
  int R = getenv("REPS") ? atoi(getenv("REPS")) : 20;
  for (int a = 4; a < argc; a++) {
    Pix *pix = pixRead(argv[a]);
    Pix *g = pixConvertTo8(pix, false);
    ImageData id(false, g);
    NetworkIO in, out;
    float sf;
    float inv = getenv("INV") ? atof(getenv("INV")) : 0.0f;
    rec.RecognizeLine(id, inv, false, false, false, &sf, &in, &out);
    char path[512];
    snprintf(path, 512, "%s%02d", argv[3], a - 4);
    std::string p = path;
    FILE *f = fopen((p + ".out").c_str(), "wb");
    int h2[2] = {out.Width(), out.NumFeatures()};
    fwrite(h2, 4, 2, f);
    for (int t = 0; t < out.Width(); t++)
      fwrite(out.f(t), 4, out.NumFeatures(), f);
    fclose(f);
    f = fopen((p + ".beam").c_str(), "w");
    RecodeBeamSearch nd(rec.GetRecoder(), rec.null_char(), rec.SimpleTextOutput(), nullptr);
    auto s = clk::now();
    for (int r = 0; r < R; r++)
      nd.Decode(out, kDictRatio, kCertOffset, worst, &rec.GetUnicharset());
    t_nd += std::chrono::duration<double, std::milli>(clk::now() - s).count() / R;
    dump(f, "nodict", nd, rec.GetUnicharset());
    RecodeBeamSearch dd(rec.GetRecoder(), rec.null_char(), rec.SimpleTextOutput(), rec.dict_);
    s = clk::now();
    for (int r = 0; r < R; r++)
      dd.Decode(out, kDictRatio, kCertOffset, worst, &rec.GetUnicharset());
    t_d += std::chrono::duration<double, std::milli>(clk::now() - s).count() / R;
    dump(f, "dict", dd, rec.GetUnicharset());
    tesseract::PointerVector<tesseract::WERD_RES> words;
    tesseract::TBOX box(0, 0, pixGetWidth(g), pixGetHeight(g));
    dd.ExtractBestPathAsWords(box, sf, false, &rec.GetUnicharset(), &words);
    fprintf(f, "words");
    for (unsigned w = 0; w < words.size(); w++) {
      tesseract::WERD_RES *wr = words[w];
      fprintf(f, "%s%s", w ? "|" : " ",
              wr->best_choice ? wr->best_choice->unichar_string().c_str() : "<null>");
    }
    fprintf(f, "\nwordperm");
    for (unsigned w = 0; w < words.size(); w++) {
      tesseract::WERD_RES *wr = words[w];
      fprintf(f, " %d", wr->best_choice ? wr->best_choice->permuter() : -1);
    }
    fprintf(f, "\n");
    fclose(f);
    pixDestroy(&pix);
  }
  printf("beam without dict mean=%.3fms  with dict mean=%.3fms\n", t_nd / (argc - 4),
         t_d / (argc - 4));
}
