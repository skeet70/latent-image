-- | Instructions entered per call, from entry to return, for each stock body and its owned twin.
module Replacement.RuntimeHelpers.Cost
  ( Cost (..)
  , fillUnits
  , fillBytes
  , copyBytes
  , compareBytes
  , Ending (..)
  , copyEnd
  , copyPadded
  , append
  , appendBounded
  , compareStrings
  , plus
  , startsWith
  , foldCharacter
  , equalIgnoringCase
  , compareBounded
  , compareBoundedIgnoringCase
  , stringLength
  , string16Length
  , findFirst
  , findLast
  , findString
  , signedDivide
  , signedDivideRemainder
  , unsignedLongDivide
  , signedLongDivide
  , formatDecimal
  , loaderFill
  , loaderCopy
  , loaderCompare
  , loaderDivide
  , loaderDivideRemainder
  ) where

import Data.Bits (countLeadingZeros, shiftL, shiftR, xor, (.&.), (.|.))
import Data.Int (Int32, Int64)
import Data.Word (Word32, Word64)

data Cost = Cost {stockCost :: Int, ownedCost :: Int}
  deriving (Eq, Show)

plus :: Cost -> Cost -> Cost
plus (Cost a b) (Cost c d) = Cost (a + c) (b + d)

when' :: Bool -> Int -> Int
when' condition value = if condition then value else 0

-- | A halfword or word fill of @n@ units.
fillUnits :: Int -> Cost
fillUnits n = Cost (7 + 3 * n) (6 + 4 * (n `div` 2))

fillBytes :: Word32 -> Int -> Cost
fillBytes to n
  | to .&. 3 /= 0 = Cost (7 + 3 * n) bytes
  | n `mod` 4 /= 0 = Cost (9 + 3 * n) bytes
  | otherwise = Cost 13 9 `plus` fillUnits (n `div` 4)
  where
    bytes = 9 + 4 * (n `div` 2)

copyBytes :: Word32 -> Word32 -> Int -> Cost
copyBytes to from n
  | n > 1024 && (to `xor` from) .&. 3 == 0 =
      let hd = 4 - fromIntegral (to .&. 3)
          (w, t) = (n - hd) `divMod` 4
       in Cost
            (31 + 5 * hd + 4 * w + when' (t > 0) (4 * t + 1))
            (24 + 4 * hd + words' (4 * w) + 4 * max 1 t)
  | odd to || odd from =
      let admit = if odd to then 2 else 4
       in Cost (start + admit + 2 + (if n == 0 then 1 else 4 * n) + 3) (ownedStart + 2 + 1 + 4 * max 1 n + 1 + 2)
  | h == 0 = Cost (start + 14) (ownedStart + 10)
  | otherwise = Cost (start + 20 + 4 * h) (ownedStart + 10 + moved + 3 + 6)
  where
    start = if n > 1024 then 7 else 4
    ownedStart = if n > 1024 then 7 else 4
    h = n `div` 2
    cached = (to .|. from) .&. 0xc0000003 == 0
    moved
      | cached && 2 * h > 6 = 1 + words' (2 * h)
      | otherwise = 4 * h + 1
    words' b = 10 * (b `div` 16) + 2 + 9 + when' (b .&. 2 /= 0) 5

-- | @k@ is the index of the first difference, or @n@.
compareBytes :: Word32 -> Word32 -> Int -> Int -> Cost
compareBytes left right n k
  | left .&. 3 /= 0 = Cost (4 + stockTail n k) (3 + ownedTail n k)
  | right .&. 3 /= 0 = Cost (6 + stockTail n k) (3 + ownedTail n k)
  | n <= 3 = Cost (8 + stockTail n k) (5 + ownedTail n k)
  | k < 4 = Cost (15 + stockTail n k) (9 + ownedTail n k)
  | otherwise = let (s, o) = next (n - 4) (k - 4) in Cost (14 + s) (10 + o)
  where
    next m j
      | m <= 3 = (6 + stockTail m j, 3 + 5 + ownedTail m j)
      | j < 4 = (9 + stockTail m j, 7 + 2 + ownedTail m j)
      | otherwise = let (s, o) = next (m - 4) (j - 4) in (9 + s, 7 + o)
    stockTail m j
      | m == 0 = 6
      | j == 0 = 13
      | j == m = 9 + 7 * (m - 1) + 2 + 4
      | otherwise = 9 + 7 * (j - 1) + 2 + 5 + 3
    ownedTail m j
      | m == 0 = 3
      | j == 0 = 7
      | j == m = 10 + 6 * (m - 1) + 2 + 3
      | otherwise = 10 + 6 * j + 3

-- | How a comparison ended after its matching prefix.
data Ending = BothEnd | LeftEnds | RightEnds | Differ | CountReached
  deriving (Eq, Show)

copyEnd :: Int -> Cost
copyEnd l = Cost (9 + when' (l > 0) (1 + 5 * l)) (if l == 0 then 4 else 7 + 4 * l)

copyPadded :: Int -> Int -> Cost
copyPadded l n
  | n == 0 = Cost 7 2
  | l == 0 = Cost (15 + 3 * n) (9 + 3 * n)
  | l >= n = Cost (8 + 7 * n) (3 + 6 * n)
  | otherwise = Cost (13 + 7 * l + 3 * (n - l)) (11 + 6 * l + 3 * (n - l))

append :: Int -> Int -> Cost
append d l = Cost (7 + when' (d > 0) (1 + 4 * d)) (3 + when' (d > 0) (3 * d + 1)) `plus` copyEnd l

appendBounded :: Int -> Int -> Int -> Cost
appendBounded d l n = Cost (8 + when' (d > 0) (4 * d + 1)) (5 + when' (d > 0) (3 * d + 2)) `plus` rest
  where
    rest
      | n == 0 = Cost 7 3
      | l == 0 = Cost 9 4
      | l < n = Cost (5 + 7 * l + 3) (5 + 7 * l + 1)
      | otherwise = Cost (5 + 3 * n + 4 * (n - 1) + 7) (5 + 3 * n + 4 * (n - 1) + 3)

compareStrings :: Int -> Ending -> Cost
compareStrings k ending = case ending of
  Differ -> Cost (16 + 9 * k) (9 + 7 * k)
  RightEnds -> Cost (16 + 9 * k) (9 + 7 * k)
  _ -> Cost (15 + 9 * k) (10 + 7 * k)

startsWith :: Int -> Ending -> Cost
startsWith k ending
  | k == 0 = case ending of
      RightEnds -> Cost 9 5
      LeftEnds -> Cost 13 10
      _ -> Cost 19 11
  | otherwise = case ending of
      RightEnds -> Cost (stock + 5) (6 + 8 * k)
      LeftEnds -> Cost (stock + 8) (10 + 8 * k)
      _ -> Cost (stock + 11) (11 + 8 * k)
  where
    stock = 18 + 10 * (k - 1)

foldCharacter :: Cost
foldCharacter = Cost 8 4

equalIgnoringCase :: Int -> Ending -> Cost
equalIgnoringCase k ending
  | ending /= BothEnd = Cost (33 + 26 * k) (19 + 13 * k)
  | k == 0 = Cost 8 10
  | otherwise = Cost (11 + 26 * k) (10 + 13 * k)

compareBounded :: Int -> Int -> Ending -> Cost
compareBounded n k ending
  | n == 0 = Cost 8 3
  | k == 0 = case ending of
      LeftEnds -> Cost 15 10
      BothEnd -> Cost 15 10
      RightEnds -> Cost 14 9
      _ -> Cost 20 11
  | otherwise = case ending of
      CountReached -> matched `plus` Cost 6 5
      Differ -> matched `plus` Cost 15 14
      RightEnds -> matched `plus` Cost 14 12
      _ -> matched `plus` Cost 14 12
  where
    matched = Cost (16 + 12 * (k - 1)) (14 + 11 * (k - 1))

compareBoundedIgnoringCase :: Int -> Int -> Ending -> Cost
compareBoundedIgnoringCase n k ending
  | n == 0 = Cost 9 8
  | k == 0 = case ending of
      Differ -> Cost 37 (8 + 13)
      _ -> Cost 19 (8 + 6 + when' (ending == BothEnd) 1 + 2)
  | otherwise = case ending of
      CountReached -> Cost (stock + 2) (8 + 17 * k + 4)
      Differ -> Cost (stock + 30) (8 + 17 * k + 13)
      _ -> Cost (stock + 11) (8 + 17 * k + 8 + when' (ending == BothEnd) 1)
  where
    stock = 13 + 26 * k + 6 * (k - 1)

stringLength, string16Length, findLast :: Int -> Cost
stringLength l
  | l == 0 = Cost 9 4
  | otherwise = Cost (11 + 4 * l) (7 + 3 * l)
string16Length l
  | l == 0 = Cost 9 4
  | otherwise = Cost (11 + 4 * l) (8 + 3 * l)
findLast l
  | l == 0 = Cost 9 4
  | otherwise = Cost (11 + 6 * l) (7 + 5 * l)

-- | The length and the index found.
findFirst :: Int -> Maybe Int -> Cost
findFirst l found = case found of
  Just 0 -> Cost 13 7
  Just k -> Cost (12 + 7 * k) (7 + 5 * k)
  Nothing
    | l == 0 -> Cost 9 7
    | otherwise -> Cost (16 + 7 * (l - 1)) (7 + 5 * l)

-- | The prefix test made at each position tried, and whether the last one matched.
findString :: [Cost] -> Bool -> Cost
findString [] _ = Cost 7 6
findString tests found = foldr plus (Cost 8 7) tests `plus` Cost (6 * t) (6 * t) `plus` ending
  where
    t = length tests
    ending
      | found = Cost (2 + 3 * (t - 1)) (1 + 3 * (t - 1))
      | otherwise = Cost (3 * t + 1) (3 * t + 1)

-- | Stock's divisor alignment: its instructions, the aligned divisor and the quotient bit.
align :: Word32 -> Word32 -> (Int, Word32, Word32)
align n d = (4 + 5 * (nibbles + 1) + 5 * (bits + 1), d2, b2)
  where
    (d0, b0) = if d .&. 0xe0000000 == 0 then (d `shiftL` 3, 8) else (d, 1)
    (nibbles, d1, b1) = grow 4 0x10000000 0 d0 b0
    (bits, d2, b2) = grow 1 0x80000000 0 d1 b1
    grow :: Int -> Word32 -> Int -> Word32 -> Word32 -> (Int, Word32, Word32)
    grow step limit count x b
      | x < limit && x < n = grow step limit (count + 1) (x `shiftL` step) (b `shiftL` step)
      | otherwise = (count, x, b)

-- | Four-bit passes of the subtract loop.
passes :: Word32 -> Word32 -> Word32 -> Int
passes n d b
  | rest == 0 || b `shiftR` 4 == 0 = 1
  | otherwise = 1 + passes rest (d `shiftR` 4) (b `shiftR` 4)
  where
    rest = foldl (\r s -> if r >= d `shiftR` s then r - d `shiftR` s else r) n [0 .. 3]

powerOfTwo :: Word32 -> Bool
powerOfTwo d = d .&. (d - 1) == 0

unsignedDivide :: Word32 -> Word32 -> Int
unsignedDivide n d
  | d == 1 = 2
  | n <= d = 8
  | powerOfTwo d = 22
  | otherwise = let (aligning, x, b) = align n d in 7 + aligning + 1 + 16 * passes n x b + 2

loaderFill :: Int -> Cost
loaderFill n
  | n == 0 = Cost 7 2
  | otherwise = Cost (8 + 3 * n) (5 + 4 * ((n + 1) `div` 2))

loaderCopy :: Word32 -> Word32 -> Int -> Cost
loaderCopy to from n
  | n == 0 = Cost 7 2
  | n >= 4 && (to .|. from) .&. 0xc0000003 == 0 = Cost stock (15 + 4 * w + when' (t > 0) (2 + 4 * t))
  | otherwise = Cost stock (8 + 4 * n)
  where
    stock = 8 + 4 * n
    (w, t) = n `divMod` 4

-- | @k@ is the index of the first difference, or @n@.
loaderCompare :: Int -> Int -> Cost
loaderCompare n k
  | n == 0 = Cost 8 3
  | k == n = Cost (9 + 6 * n) (7 + 6 * n)
  | k == 0 = Cost 15 9
  | otherwise = Cost (14 + 6 * k) (9 + 6 * k)

loaderDivide, loaderDivideRemainder :: Word32 -> Word32 -> Cost
loaderDivide n d = Cost (unsignedDivide n d) owned
  where
    k = countLeadingZeros d - countLeadingZeros n
    owned
      | d == 1 = 2
      | n <= d = 8
      | powerOfTwo d = 11
      | otherwise = 16 + 16 * passes n (d `shiftL` k) (1 `shiftL` k)
loaderDivideRemainder n d = Cost 8 8 `plus` loaderDivide n d

signedDivide :: Int32 -> Int32 -> Cost
signedDivide n d = Cost 2 2 `plus` signedCore n d

signedCore :: Int32 -> Int32 -> Cost
signedCore n d
  | b == 1 = Cost 7 7
  | a <= b = Cost 12 12
  | powerOfTwo b = Cost 27 16
  | otherwise =
      let (aligning, x, bit) = align a b
          k = countLeadingZeros b - countLeadingZeros a
       in Cost
            (10 + aligning + 1 + 16 * passes a x bit + 3)
            (10 + 7 + 16 * passes a (b `shiftL` k) (1 `shiftL` k) + 3)
  where
    a = magnitude n
    b = magnitude d
    magnitude v = fromIntegral (abs (fromIntegral v :: Int)) :: Word32

-- | The digits come from ten divides by powers of ten in stock and from multiplications in the owned body.
formatDecimal :: Word32 -> Word32 -> Int -> Word32 -> Cost
formatDecimal buffer value width mode
  | width < count = Cost (divided + 6) (13 + 6 * count)
  | otherwise = Cost (divided + 4 + filled + 4 + stockCost (copyBytes (buffer + fromIntegral start) 0 count) + 7) owned
  where
    count = if value == 0 then 0 else length (show value)
    divided = 11 + stockCost (fillBytes 0 16) + 6 + sum (zipWith place remainders powers)
    powers = take 10 (iterate (`div` 10) 1000000000)
    remainders = scanl mod value powers
    place v p = 27 + 2 * unsignedDivide v p
    fill = stockCost (fillBytes buffer width)
    (filled, start)
      | mode < 2 = (8 + fill, width - count)
      | mode < 4 = (12 + fill, width - count)
      | otherwise = (6, 0)
    padding = if mode < 4 then width - count else 0
    owned = 22 + when' (count > 0) (5 + 16 * count) + when' (padding > 0) (1 + 3 * padding)

signedDivideRemainder :: Int32 -> Int32 -> Cost
signedDivideRemainder n d = Cost 8 8 `plus` signedCore n d

unsignedLongDivide :: Word64 -> Word64 -> Cost
unsignedLongDivide n d
  | d == 0 = Cost 9 8
  | otherwise = Cost (26 + stockLong unsignedQuotient n d) (ownedLong n d)

signedLongDivide :: Int64 -> Int64 -> Cost
signedLongDivide n d
  | d == 0 = Cost 11 10
  | otherwise =
      Cost
        (50 + when' (n < 0) 4 + when' (d < 0) 4 + when' ((n < 0) /= (d < 0)) 2 + stockLong signedQuotient a b)
        (26 + ownedLong a b)
  where
    (a, b) = (magnitude n, magnitude d)
    magnitude v = if v < 0 then negate (fromIntegral v) else fromIntegral v

-- | What one quotient-digit correction costs when adding the divisor carries, when the digit drops by two, and when
-- it drops by one without a carry.
data Correction = Correction {carries :: Int, dropsTwo :: Int, dropsOne :: Int}

-- | What a stock 64-bit quotient function costs beyond 'digits'. The @wide@ fields are for divisors above 32 bits.
data Quotient = Quotient
  { belowDivisor :: Int
  , belowCorrections :: (Correction, Correction)
  , topBitSet :: Int
  , normalizedFirst :: Int
  , largerDivisor :: Int
  , wideTopBitSet :: Int
  , wideDivisor :: Int
  , wideCorrections :: (Correction, Correction)
  }

-- | @0x89c484@ and @0x89bf94@, base-65536 long division on the loader's 32-bit divide, @0x89c918@ included.
unsignedQuotient, signedQuotient :: Quotient
unsignedQuotient = Quotient 71 (Correction 4 7 8, Correction 5 6 8) 71 105 19 44 96 (Correction 4 7 9, Correction 4 7 9)
signedQuotient = Quotient 56 (Correction 4 7 8, Correction 4 6 7) 58 94 4 30 84 (Correction 5 7 9, Correction 5 7 9)

stockLong :: Quotient -> Word64 -> Word64 -> Int
stockLong quotient n d
  | dh == 0 && nh < dl = belowDivisor quotient + digits (n `shiftL` s) low (belowCorrections quotient)
  | dh == 0 && s == 0 = topBitSet quotient + lastDigits (fromIntegral (nh - dl)) nl
  | dh == 0 =
      normalizedFirst quotient + digits (n `shiftR` (32 - s)) low (Correction 5 7 9, Correction 4 7 8)
        + lastDigits ((n `shiftR` (32 - s)) `mod` fromIntegral low) (word (n `shiftL` s))
  | dh > nh = largerDivisor quotient
  | s == 0 = wideTopBitSet quotient
  | otherwise = wideDivisor quotient + digits upper high (wideCorrections quotient) + correction
  where
    word w = w .&. 0xffffffff
    (nl, dl) = (word n, fromIntegral d :: Word32)
    (nh, dh) = (fromIntegral (n `shiftR` 32) :: Word32, fromIntegral (d `shiftR` 32) :: Word32)
    s = countLeadingZeros (if dh == 0 then dl else dh)
    low = dl `shiftL` s
    lastDigits rest next = digits (rest `shiftL` 32 .|. next) low (Correction 5 7 9, Correction 4 6 7)
    aligned = d `shiftL` s
    high = fromIntegral (aligned `shiftR` 32) :: Word32
    upper = n `shiftR` (32 - s)
    (q, r) = upper `divMod` fromIntegral high
    partial = q * word aligned
    correction
      | r < partial `shiftR` 32 = 3
      | r == partial `shiftR` 32 && word partial > word (n `shiftL` s) = 10
      | otherwise = 7

-- | The four loader divides and two corrections that divide @n@ by a normalized @d@.
digits :: Word64 -> Word32 -> (Correction, Correction) -> Int
digits n d (first, second) = 16 + 2 * unsignedDivide top dh + 2 * unsignedDivide rest dh + adjust first p1 r1 + adjust second p2 r2
  where
    (dh, dl) = (d `shiftR` 16, fromIntegral (d .&. 0xffff) :: Word64)
    wide = fromIntegral d :: Word64
    top = fromIntegral (n `shiftR` 32) :: Word32
    digit v next = let (q, m) = v `divMod` dh in (fromIntegral q * dl, (fromIntegral m `shiftL` 16) .|. next)
    (p1, r1) = digit top ((n `shiftR` 16) .&. 0xffff)
    rest = fromIntegral (settled p1 r1) :: Word32
    (p2, r2) = digit rest (n .&. 0xffff)
    settled p r
      | p <= r = r - p
      | overflows r || p <= r + wide = r + wide - p
      | otherwise = r + 2 * wide - p
    overflows r = r + wide > 0xffffffff
    adjust correction p r
      | p <= r = 0
      | overflows r = carries correction
      | p > r + wide = dropsTwo correction
      | otherwise = dropsOne correction

ownedLong :: Word64 -> Word64 -> Int
ownedLong n d
  | n < d = 11
  | d > 0x80000000 = 41 + 10 * (countLeadingZeros d - countLeadingZeros n)
  | nh < d = 20 + step nh nl
  | otherwise = 27 + step 0 nh + step (nh `mod` d) nl
  where
    (nh, nl) = (n `shiftR` 32, n .&. 0xffffffff)
    leading v = countLeadingZeros (fromIntegral v :: Word32)
    step :: Word64 -> Word64 -> Int
    step hi lo
      | hi == 0 && lo < d = 6
      | hi == 0 = 18 + 15 * (8 - (leading lo - leading d + 31) `div` 4)
      | otherwise = 16 + 15 * (8 - max 0 (leading hi - leading d - 1) `div` 4)
