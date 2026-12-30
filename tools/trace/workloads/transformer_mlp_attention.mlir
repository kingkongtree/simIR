module {
  func.func @attention_slice(%q: tensor<16x16xf32>, %k: tensor<16x16xf32>, %mask: tensor<16x16xf32>) -> tensor<16x16xf32> {
    %cst = arith.constant -3.40282347e+38 : f32
    %scale = arith.constant 0.125 : f32
    %zero = arith.constant dense<0.0> : tensor<16x16xf32>
    %kt_init = arith.constant dense<0.0> : tensor<16x16xf32>
    %kt = linalg.transpose ins(%k : tensor<16x16xf32>) outs(%kt_init : tensor<16x16xf32>) permutation = [1, 0]
    %scores = linalg.matmul ins(%q, %kt : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) -> tensor<16x16xf32>
    %masked = linalg.generic {
        indexing_maps = [affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>],
        iterator_types = ["parallel", "parallel"]}
        ins(%scores, %mask : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) {
      ^bb0(%s: f32, %m: f32, %acc: f32):
        %scaled = arith.mulf %s, %scale : f32
        %sum = arith.addf %scaled, %m : f32
        %clamped = arith.maximumf %sum, %cst : f32
        linalg.yield %clamped : f32
    } -> tensor<16x16xf32>
    return %masked : tensor<16x16xf32>
  }
  func.func @mlp_slice(%x: tensor<16x16xf32>, %w0: tensor<16x16xf32>, %w1: tensor<16x16xf32>, %b: tensor<16x16xf32>) -> tensor<16x16xf32> {
    %zero = arith.constant dense<0.0> : tensor<16x16xf32>
    %c0f = arith.constant 0.0 : f32
    %h0 = linalg.matmul ins(%x, %w0 : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) -> tensor<16x16xf32>
    %h1 = linalg.generic {
        indexing_maps = [affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>],
        iterator_types = ["parallel", "parallel"]}
        ins(%h0, %b : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) {
      ^bb0(%in: f32, %bias: f32, %acc: f32):
        %s = arith.addf %in, %bias : f32
        %a = arith.maximumf %s, %c0f : f32
        linalg.yield %a : f32
    } -> tensor<16x16xf32>
    %h2 = linalg.matmul ins(%h1, %w1 : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) -> tensor<16x16xf32>
    return %h2 : tensor<16x16xf32>
  }
}
