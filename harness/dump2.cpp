// dump2 <traineddata> <out_prefix> <img...> : .in/.out dump per image + Tesseract Forward-only and prep times
#include "lstmrecognizer.h"
#include "tessdatamanager.h"
#include "imagedata.h"
#include "networkio.h"
#include "input.h"
#include <allheaders.h>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <vector>
using namespace tesseract;
using clk = std::chrono::steady_clock;
struct Acc : LSTMRecognizer {
  using LSTMRecognizer::network_;
  using LSTMRecognizer::scratch_space_;
  using LSTMRecognizer::randomizer_;
  using LSTMRecognizer::SetRandomSeed;
};
static double med(std::vector<double> v) {
  std::sort(v.begin(), v.end());
  return v[v.size() / 2];
}
int main(int argc, char **argv) {
  TessdataManager mgr;
  if (!mgr.Init(argv[1]))
    return 1;
  Acc rec;
  if (!rec.Load(nullptr, "", &mgr))
    return 1;
  int R = getenv("REPS") ? atoi(getenv("REPS")) : 200;
  double sum_prep = 0, sum_fwd = 0;
  for (int a = 3; a < argc; a++) {
    Pix *pix = pixRead(argv[a]);
    Pix *g = pixConvertTo8(pix, false);
    ImageData id(false, g);
    NetworkIO in, out;
    float sf;
    rec.RecognizeLine(id, 0.0f, false, false, false, &sf, &in, &out);
    char path[512];
    snprintf(path, 512, "%s%02d", argv[2], a - 3);
    std::string p = path;
    FILE *f = fopen((p + ".in").c_str(), "wb");
    int hdr[4] = {in.stride_map().Size(FD_HEIGHT), in.stride_map().Size(FD_WIDTH), in.NumFeatures(),
                  in.int_mode()};
    fwrite(hdr, 4, 4, f);
    for (int t = 0; t < in.Width(); t++) {
      if (in.int_mode())
        fwrite(in.i(t), 1, in.NumFeatures(), f);
      else
        fwrite(in.f(t), 4, in.NumFeatures(), f);
    }
    fclose(f);
    f = fopen((p + ".out").c_str(), "wb");
    int h2[2] = {out.Width(), out.NumFeatures()};
    fwrite(h2, 4, 2, f);
    for (int t = 0; t < out.Width(); t++)
      fwrite(out.f(t), 4, out.NumFeatures(), f);
    fclose(f);
    std::vector<double> tp, tf;
    for (int r = 0; r < R; r++) {
      auto s = clk::now();
      rec.SetRandomSeed();
      int mw = rec.network_->XScaleFactor();
      float isf;
      Image px = Input::PrepareLSTMInputs(id, rec.network_, mw, &isf);
      NetworkIO inp;
      inp.set_int_mode(rec.IsIntMode());
      rec.SetRandomSeed();
      Input::PreparePixInput(rec.network_->InputShape(), px, &rec.randomizer_, &inp);
      auto m = clk::now();
      NetworkIO o;
      rec.network_->Forward(false, inp, nullptr, &rec.scratch_space_, &o);
      auto e = clk::now();
      px.destroy();
      tp.push_back(std::chrono::duration<double, std::milli>(m - s).count());
      tf.push_back(std::chrono::duration<double, std::milli>(e - m).count());
    }
    printf("%s W=%d prep_med=%.3fms fwd_med=%.3fms fwd_min=%.3fms\n", path,
           in.stride_map().Size(FD_WIDTH), med(tp), med(tf),
           *std::min_element(tf.begin(), tf.end()));
    sum_prep += med(tp);
    sum_fwd += med(tf);
    pixDestroy(&pix);
  }
  printf("MEAN prep=%.3fms fwd=%.3fms\n", sum_prep / (argc - 3), sum_fwd / (argc - 3));
}
