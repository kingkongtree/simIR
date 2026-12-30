module {
  func.func @gemm_epilogue(%lhs: tensor<16x16xi8>, %rhs: tensor<16x16xi8>, %bias: tensor<16x16xi32>) -> tensor<16x16xi8> {
    %c0_i32 = arith.constant 0 : i32
    %zero32 = arith.constant dense<0> : tensor<16x16xi32>
    %mm = linalg.matmul ins(%lhs, %rhs : tensor<16x16xi8>, tensor<16x16xi8>) outs(%zero32 : tensor<16x16xi32>) -> tensor<16x16xi32>
    %sum = linalg.generic {
        indexing_maps = [affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>],
        iterator_types = ["parallel", "parallel"]}
        ins(%mm, %bias : tensor<16x16xi32>, tensor<16x16xi32>) outs(%zero32 : tensor<16x16xi32>) {
      ^bb0(%in: i32, %b: i32, %acc: i32):
        %s = arith.addi %in, %b : i32
        linalg.yield %s : i32
    } -> tensor<16x16xi32>
    %zero8 = arith.constant dense<0> : tensor<16x16xi8>
    %out = linalg.generic {
        indexing_maps = [affine_map<(d0, d1) -> (d0, d1)>, affine_map<(d0, d1) -> (d0, d1)>],
        iterator_types = ["parallel", "parallel"]}
        ins(%sum : tensor<16x16xi32>) outs(%zero8 : tensor<16x16xi8>) {
      ^bb0(%in: i32, %acc: i8):
        %relu = arith.maxsi %in, %c0_i32 : i32
        %t = arith.trunci %relu : i32 to i8
        linalg.yield %t : i8
    } -> tensor<16x16xi8>
    return %out : tensor<16x16xi8>
  }
}
