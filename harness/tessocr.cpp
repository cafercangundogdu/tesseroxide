// tessocr <tessdata> <lang> <psm> <reps> <img...> : per-line text (tab), p50 to stderr
#include <tesseract/baseapi.h>
#include <leptonica/allheaders.h>
#include <chrono>
#include <algorithm>
#include <vector>
#include <cstdio>
#include <cstdlib>
#include <string>
int main(int argc, char **argv) {
  tesseract::TessBaseAPI api;
  api.Init(argv[1], argv[2], tesseract::OEM_LSTM_ONLY);
  api.SetPageSegMode((tesseract::PageSegMode)atoi(argv[3]));
  int R = atoi(argv[4]);
  std::vector<double> ts;
  for (int a = 5; a < argc; a++) {
    Pix *p = pixRead(argv[a]);
    std::string out;
    for (int r = 0; r < R; r++) {
      auto s = std::chrono::steady_clock::now();
      api.SetImage(p);
      char *t = api.GetUTF8Text();
      ts.push_back(
          std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - s).count());
      if (r == 0)
        out = t;
      delete[] t;
    }
    for (auto &c : out)
      if (c == '\n')
        c = ' ';
    printf("%s\t%s\n", argv[a], out.c_str());
    pixDestroy(&p);
  }
  std::sort(ts.begin(), ts.end());
  double sum = 0;
  for (double x : ts)
    sum += x;
  fprintf(stderr, "n=%zu p50=%.2fms p90=%.2fms ort=%.2fms\n", ts.size(), ts[ts.size() / 2],
          ts[ts.size() * 9 / 10], sum / ts.size());
}
