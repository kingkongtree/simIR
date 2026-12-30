module {
  func.func @conv_layout_pack(%input: tensor<1x8x8x4xi8>, %filter: tensor<3x3x4x8xi8>, %bias: tensor<1x6x6x8xi32>) -> tensor<1x6x6x8xi8> {
    %c0_i32 = arith.constant 0 : i32
    %zero32 = arith.constant dense<0> : tensor<1x6x6x8xi32>
    %conv = linalg.conv_2d_nhwc_hwcf {dilations = dense<1> : tensor<2xi64>, strides = dense<1> : tensor<2xi64>} ins(%input, %filter : tensor<1x8x8x4xi8>, tensor<3x3x4x8xi8>) outs(%zero32 : tensor<1x6x6x8xi32>) -> tensor<1x6x6x8xi32>
    %sum = linalg.generic {
        indexing_maps = [affine_map<(d0, d1, d2, d3) -> (d0, d1, d2, d3)>, affine_map<(d0, d1, d2, d3) -> (d0, d1, d2, d3)>, affine_map<(d0, d1, d2, d3) -> (d0, d1, d2, d3)>],
        iterator_types = ["parallel", "parallel", "parallel", "parallel"]}
        ins(%conv, %bias : tensor<1x6x6x8xi32>, tensor<1x6x6x8xi32>) outs(%zero32 : tensor<1x6x6x8xi32>) {
      ^bb0(%in: i32, %b: i32, %acc: i32):
        %s = arith.addi %in, %b : i32
        linalg.yield %s : i32
    } -> tensor<1x6x6x8xi32>
    %zero8 = arith.constant dense<0> : tensor<1x6x6x8xi8>
    %out = linalg.generic {
        indexing_maps = [affine_map<(d0, d1, d2, d3) -> (d0, d1, d2, d3)>, affine_map<(d0, d1, d2, d3) -> (d0, d1, d2, d3)>],
        iterator_types = ["parallel", "parallel", "parallel", "parallel"]}
        ins(%sum : tensor<1x6x6x8xi32>) outs(%zero8 : tensor<1x6x6x8xi8>) {
      ^bb0(%in: i32, %acc: i8):
        %relu = arith.maxsi %in, %c0_i32 : i32
        %t = arith.trunci %relu : i32 to i8
        linalg.yield %t : i8
    } -> tensor<1x6x6x8xi8>
    return %out : tensor<1x6x6x8xi8>
  }
}
