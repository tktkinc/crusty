let double = |n| n * 2;
let numbers = vec![3, 5, 13];
println!("Input {numbers:?}");
numbers.into_iter().map(double).sum::<i32>()
