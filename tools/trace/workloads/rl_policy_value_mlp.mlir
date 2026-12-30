module {
  func.func @rl_policy_value_mlp(%obs: tensor<16x16xf32>, %w0: tensor<16x16xf32>, %b0: tensor<16x16xf32>, %w1: tensor<16x16xf32>) -> tensor<16x16xf32> {
    %zero = arith.constant dense<0.0> : tensor<16x16xf32>
    %c0f = arith.constant 0.0 : f32
    %h = linalg.matmul ins(%obs, %w0 : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) -> tensor<16x16xf32>
    %a = linalg.generic {
        indexing_maps = [affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>],
        iterator_types = ["parallel", "parallel"]}
        ins(%h, %b0 : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) {
      ^bb0(%in: f32, %bias: f32, %acc: f32):
        %s = arith.addf %in, %bias : f32
        %r = arith.maximumf %s, %c0f : f32
        linalg.yield %r : f32
    } -> tensor<16x16xf32>
    %out = linalg.matmul ins(%a, %w1 : tensor<16x16xf32>, tensor<16x16xf32>) outs(%zero : tensor<16x16xf32>) -> tensor<16x16xf32>
    return %out : tensor<16x16xf32>
  }
}
