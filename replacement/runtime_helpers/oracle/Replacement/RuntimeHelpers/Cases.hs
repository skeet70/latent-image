-- | One call of one helper: its arguments, its memory and what it costs.
module Replacement.RuntimeHelpers.Cases
  ( Call (..)
  , Pages (..)
  , arena
  , uncached
  , calls
  , loaderCalls
  ) where

import Data.Bits (shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Int (Int32, Int64)
import Data.List (unfoldr)
import Data.Word (Word32, Word64, Word8)
import Replacement.RuntimeHelpers.Cost

-- | What backs the bytes a call works on.
data Pages = Dram | InterruptController
  deriving (Eq, Show)

data Call = Call
  { callHelper :: String
  , callArguments :: [Word32]
  , callPages :: Pages
  , callMemory :: B.ByteString
  , -- | Absent where no formula is claimed.
    callCost :: Maybe Cost
  }

-- | The cached address of a call's memory.
arena :: Word32
arena = 0x00200000

-- | The alias bit of a non-cacheable address.
uncached :: Word32
uncached = 0x40000000

draws :: Word64 -> [Word32]
draws = unfoldr (\s -> let s' = s * 6364136223846793005 + 1442695040888963407 in Just (fromIntegral (s' `shiftR` 32), s'))

noise :: Word64 -> Int -> B.ByteString
noise seed count = B.pack (map fromIntegral (take count (draws seed)))

-- | @memory@ with @bytes@ at @at@.
place :: Int -> B.ByteString -> B.ByteString -> B.ByteString
place at bytes memory = B.concat [B.take at memory, bytes, B.drop (at + B.length bytes) memory]

page :: Word64 -> B.ByteString
page seed = noise seed 0x400

calls :: [Call]
calls = concat [fills, copies, comparisons, strings, strings16, characters, decimals, divides, longDivides]

loaderCalls :: [Call]
loaderCalls =
  [ dram "xm1_rt_loader_fill" [view + arena + 0x40 + to, value, fromIntegral n] (page 3) (loaderFill n)
  | view <- [0, uncached], to <- [0 .. 3], n <- [0 .. 18] ++ [31, 32, 33, 100], value <- [0x5a, 0xffffff80] ]
    ++ [ copy (toView + arena + 0x40 + to) (fromView + arena + 0x140 + from) n (page 5)
       | (toView, fromView) <- [(0, 0), (uncached, 0), (0, uncached), (uncached, uncached)]
       , to <- [0 .. 3], from <- [0 .. 3], n <- [0 .. 24] ++ [31, 32, 33, 64, 66] ]
    ++ [ copy (view + arena + 0x40) (view + fromIntegral (toInteger arena + 0x40 + gap)) n (page 6)
       | view <- [0, uncached], gap <- [-20, -17, -16, -12] ++ [-8 .. 8] ++ [12, 16, 17, 20]
       , n <- [1, 2, 3, 4, 5, 7, 8, 10, 15, 16, 31, 32, 47, 101] ]
    ++ [ copy (arena + 0x40 + a .&. 0xff) (arena + 0x1400 + b .&. 0xff) (fromIntegral (c `mod` 4000)) (noise 9 0x3000)
       | (a, b, c) <- take 40 (triples (draws 10)) ]
    ++ [ copy (arena + 0x40) (arena + 0x1040) n (noise 7 0x2000) | n <- [1024, 1025, 2047, 4000] ]
    ++ [ comparison left right n k | left <- [0 .. 3], right <- [0 .. 3], n <- [0 .. 13], k <- [0 .. n] ]
    ++ [ comparison 0 0 n k | n <- [100, 255], k <- [0, 1, 50, 97, 98, 99, n] ]
    ++ [ dram helper [n, d] (page 17) (cost n d)
       | (n, d) <- operands, d /= 0
       , (helper, cost) <- [("xm1_rt_loader_uidiv", loaderDivide), ("xm1_rt_loader_uidivmod", loaderDivideRemainder)] ]
    ++ [ Call helper [n, 0] Dram (page 17) Nothing
       | helper <- ["xm1_rt_loader_uidiv", "xm1_rt_loader_uidivmod"], n <- [0, 1, 0x7fffffff, 0x80000000, 0xffffffff] ]
  where
    copy to from n memory = dram "xm1_rt_loader_copy" [to, from, fromIntegral n] memory (loaderCopy to from n)
    comparison left right n k =
      let (a, b, memory) = compared left right n k
       in dram "xm1_rt_loader_compare" [a, b, fromIntegral n] memory (loaderCompare n k)
    operands = [(a, b) | a <- edges, b <- edges] ++ map narrow (take 1200 (triples (draws 21)))
    edges =
      [ 0, 1, 2, 3, 5, 7, 8, 10, 16, 20, 100, 255, 256, 1000, 65535, 65536, 0x0fffffff, 0x10000000, 0x1fffffff, 0x20000000
      , 0x7fffffff, 0x80000000, 0x80000001, 0xfffffffe, 0xffffffff ]
    narrow (a, b, c) = (a `shiftR` fromIntegral (c .&. 31), b `shiftR` fromIntegral (c `shiftR` 5 .&. 31))

dram :: String -> [Word32] -> B.ByteString -> Cost -> Call
dram helper arguments memory cost = Call helper arguments Dram memory (Just cost)

fills :: [Call]
fills =
  [ dram "xm1_rt_fill_u16" [view + arena + 0x40 + to, value, fromIntegral n] (page 1) (fillUnits n)
  | view <- [0, uncached], to <- [0, 2], n <- lengths, value <- values ]
    ++ [ dram "xm1_rt_fill_u32" [view + arena + 0x40 + to, value, fromIntegral n] (page 2) (fillUnits n)
       | view <- [0, uncached], to <- [0, 4], n <- lengths, value <- values ]
    ++ [ dram "xm1_rt_fill_bytes" [view + at, value, fromIntegral n] (page 3) (fillBytes at n)
       | view <- [0, uncached], to <- [0 .. 3], let at = arena + 0x40 + to, n <- lengths, value <- values ]
    ++ [ Call "xm1_rt_fill_u32" [0xfffb3010, 0x01020304, fromIntegral n] InterruptController (B.replicate 0x100 0) (Just (fillUnits n))
       | n <- [0 .. 9] ]
    ++ [ dram "xm1_rt_fill_u32" [arena + 0x40, 0xdeadbeef, fromIntegral n] (noise 4 0x2000) (fillUnits n) | n <- [500, 1001, 1500] ]
  where
    lengths = [0 .. 18] ++ [31, 32, 33, 64, 100]
    values = [0x5a, 0xffffff80]

copies :: [Call]
copies =
  [ copy (toView + arena + 0x40 + to) (fromView + arena + 0x140 + from) n (page 5)
  | (toView, fromView) <- [(0, 0), (uncached, 0), (0, uncached), (uncached, uncached)]
  , to <- [0 .. 3], from <- [0 .. 3], n <- [0 .. 24] ++ [31, 32, 33, 40, 47, 64, 66] ]
    ++ [ copy (view + arena + 0x40) (view + fromIntegral (toInteger arena + 0x40 + gap)) n (page 6)
       | view <- [0, uncached], gap <- [-20, -17, -16, -12] ++ [-8 .. -1] ++ [1 .. 8] ++ [12, 16, 17, 20]
       , n <- [1, 2, 3, 4, 7, 8, 10, 15, 16, 18, 31, 32, 47, 64, 101] ]
    ++ [ copy (view + arena + 0x40 + to) (view + arena + 0x1040 + from) n (noise 7 0x2000)
       | view <- [0, uncached], to <- [0 .. 3], from <- [0 .. 3], n <- [1022 .. 1032] ]
    ++ [ copy (arena + 0x40 + to) (fromIntegral (toInteger arena + 0x40 + toInteger to + gap)) n (noise 8 0x1000)
       | to <- [0, 1], gap <- [-36, -8, -4, 4, 8, 36], n <- [1025, 1500] ]
    ++ [ copy (arena + 0x40 + a .&. 0xff) (arena + 0x1400 + b .&. 0xff) (fromIntegral (c `mod` 4000)) (noise 9 0x3000)
       | (a, b, c) <- take 40 (triples (draws 10)) ]
  where
    copy to from n memory = dram "xm1_rt_copy_bytes" [to, from, fromIntegral n] memory (copyBytes to from n)

triples :: [a] -> [(a, a, a)]
triples (a : b : c : rest) = (a, b, c) : triples rest
triples _ = []

comparisons :: [Call]
comparisons =
  [ comparison left right n k
  | left <- [0 .. 3], right <- [0 .. 3], n <- [0 .. 13], k <- [0 .. n] ]
    ++ [comparison 0 0 n k | n <- [100, 255], k <- [0, 1, 50, 97, 98, 99, n]]
    ++ [ Call "xm1_rt_compare_bytes" [a, b, fromIntegral n] InterruptController (B.concat [text, text]) (Just (compareBytes a b n n))
       | n <- [0, 4 .. 32]
       , let (a, b) = (0xfffb3000, 0xfffb3080)
             text = noise 11 0x80 ]
  where
    comparison left right n k =
      let (a, b, memory) = compared left right n k
       in dram "xm1_rt_compare_bytes" [a, b, fromIntegral n] memory (compareBytes a b n k)

-- | Two byte strings at these offsets that differ first at @k@, or not in @n@ bytes.
compared :: Word32 -> Word32 -> Int -> Int -> (Word32, Word32, B.ByteString)
compared left right n k = (a, b, place (offset b) other (place (offset a) text (page 12)))
  where
    text = noise 11 (n + 4)
    other = if k < n then place k (B.singleton (B.index text k `xor` 0x81)) text else text
    a = arena + 0x40 + left
    b = arena + 0x240 + right

offset :: Word32 -> Int
offset address = fromIntegral (address - arena)

-- | Nonzero characters, letters of both cases and bytes above 0x7f among them.
characters' :: Word64 -> Int -> [Word8]
characters' seed count = take count (map (\w -> B.index alphabet (fromIntegral w `mod` B.length alphabet)) (draws seed))
  where
    alphabet = B.pack ([0x41 .. 0x5a] ++ [0x61 .. 0x7a] ++ [0x20, 0x31, 0x60, 0x7b, 0x7f, 0x80, 0xc1, 0xe1, 0xff])

-- | Two strings and the length of their common prefix.
data Pair = Pair Int [Word8] [Word8] Ending

pairs :: [Pair]
pairs =
  [ Pair k (common ++ left) (common ++ right) ending
  | k <- [0 .. 9]
  , let common = characters' (20 + fromIntegral k) k
  , (left, right, ending) <-
      [ ([], [], BothEnd), ([], [0x62, 0x63], LeftEnds), ([0x62, 0x63], [], RightEnds)
      , ([0x62, 0x63], [0x64], Differ), ([0xe2], [0x62], Differ), ([0x35], [0xb5], Differ) ] ]

strings :: [Call]
strings =
  [ call "xm1_rt_string_copy_end" [to, from + shift] [(from + shift, z l)] (copyEnd l) | shift <- [0 .. 3], l <- [0 .. 12] ]
    ++ [ call "xm1_rt_string_copy_padded" [to, from, fromIntegral n] [(from, z l)] (copyPadded l n) | l <- [0 .. 8], n <- [0 .. 12] ]
    ++ [ call "xm1_rt_string_append" [to, from] [(to, z d), (from, z l)] (append d l) | d <- [0 .. 6], l <- [0 .. 6] ]
    ++ [ call "xm1_rt_string_append_bounded" [to, from, fromIntegral n] [(to, z d), (from, z l)] (appendBounded d l n)
       | d <- [0 .. 4], l <- [0 .. 6], n <- [0 .. 8] ]
    ++ concat
      [ [ call "xm1_rt_string_compare" [to, from] memory (compareStrings k ending)
        , call "xm1_rt_string_equal" [to, from] memory (Cost 6 5 `plus` compareStrings k ending)
        , call "xm1_rt_string_starts_with" [to, from] memory (startsWith k (if ending == BothEnd then RightEnds else ending)) ]
      | Pair k left right ending <- pairs, let memory = [(to, left ++ [0]), (from, right ++ [0])] ]
    ++ [ call "xm1_rt_string_equal_ignoring_case" [to, from] [(to, left ++ [0]), (from, swapCase right ++ [0])] (equalIgnoringCase k ending)
       | Pair k left right ending <- pairs ]
    ++ [ call helper [to, from, fromIntegral n] [(to, left ++ [0]), (from, fold right ++ [0])] (cost n matched outcome)
       | Pair k left right ending <- pairs, n <- [0 .. k + 2]
       , let (matched, outcome) = if n <= k then (n, CountReached) else (k, ending)
       , (helper, fold, cost) <-
           [ ("xm1_rt_string_compare_bounded", id, compareBounded)
           , ("xm1_rt_string_compare_bounded_ignoring_case", swapCase, compareBoundedIgnoringCase) ] ]
    ++ [ call "xm1_rt_string_length" [to + shift] [(to + shift, z l)] (stringLength l) | shift <- [0 .. 3], l <- [0 .. 12] ]
    ++ [ call helper [to, character] [(to, text ++ [0])] (cost text)
       | l <- [0 .. 9], let body = replicate l 0x61, at <- [0 .. l], again <- [False, True]
       , let text = if at == l then body else take at body ++ [0xe5] ++ drop (at + 1) (if again then replicate l 0xe5 else body)
       , (helper, character, cost) <-
           [ ("xm1_rt_string_find_first", 0xffffffe5, \t -> findFirst l (index 0xe5 t))
           , ("xm1_rt_string_find_first", 0xe5, \_ -> findFirst l Nothing)
           , ("xm1_rt_string_find_first", 0, \_ -> findFirst l Nothing)
           , ("xm1_rt_string_find_last", 0xffffffe5, \_ -> findLast l) ] ]
    ++ [ call "xm1_rt_string_find_string" [to, from] [(to, text ++ [0]), (from, pattern' ++ [0])] (searchCost text pattern')
       | text <- map bytes ["", "a", "ab", "aab", "abcabd", "aaaaab", "xyz"], pattern' <- map bytes ["", "a", "ab", "abd", "b", "zz", "xyzw"] ]
  where
    to = arena + 0x40
    from = arena + 0x240
    z l = characters' (40 + fromIntegral l) l ++ [0]
    call helper arguments memory = dram helper arguments (foldr (\(at, text) -> place (offset at) (B.pack text)) (page 13) memory)
    index c = lookup c . flip zip [0 ..]
    bytes = map (fromIntegral . fromEnum)

swapCase :: [Word8] -> [Word8]
swapCase = map (\c -> if (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) then c `xor` 0x20 else c)

searchCost :: [Word8] -> [Word8] -> Cost
searchCost text pattern' = go [] text
  where
    go tests [] = findString tests False
    go tests rest =
      let k = length (takeWhile id (zipWith (==) rest pattern'))
          ending
            | k == length pattern' = RightEnds
            | k == length rest = LeftEnds
            | otherwise = Differ
          tests' = tests ++ [startsWith k ending]
       in if ending == RightEnds then findString tests' True else go tests' (drop 1 rest)

strings16 :: [Call]
strings16 =
  [ call "xm1_rt_string16_copy_end" [to, from] [(from, z l)] (copyEnd l) | l <- [0 .. 12] ]
    ++ [ call "xm1_rt_string16_copy_padded" [to, from, fromIntegral n] [(from, z l)] (copyPadded l n) | l <- [0 .. 8], n <- [0 .. 12] ]
    ++ [ call "xm1_rt_string16_append" [to, from] [(to, z d), (from, z l)] (append d l) | d <- [0 .. 6], l <- [0 .. 6] ]
    ++ [ call "xm1_rt_string16_compare" [to, from] [(to, map wide left ++ [0]), (from, map wide right ++ [0])] (compareStrings k ending)
       | Pair k left right ending <- pairs ]
    ++ [ call "xm1_rt_string16_length" [to] [(to, z l)] (string16Length l) | l <- [0 .. 12] ]
  where
    to = arena + 0x40
    from = arena + 0x240
    wide c = 0x100 * fromIntegral c :: Word32
    z l = map wide (characters' (60 + fromIntegral l) l) ++ [0]
    halves = B.pack . concatMap (\w -> [fromIntegral w, fromIntegral (w `shiftR` 8)])
    call helper arguments memory = dram helper arguments (foldr (\(at, text) -> place (offset at) (halves text)) (page 14) memory)

characters :: [Call]
characters =
  [ dram helper [c] (page 15) foldCharacter
  | helper <- ["xm1_rt_ascii_upper", "xm1_rt_ascii_lower"], c <- [0 .. 0xff] ++ [0x161, 0xffffff80, 0xffffffe1, 0x80000041] ]

decimals :: [Call]
decimals =
  [ dram "xm1_rt_format_decimal" [arena + 0x40 + at, value, width, mode] (page 16) (formatDecimal (arena + 0x40 + at) value (fromIntegral width) mode)
  | at <- [0, 1], value <- [0, 1, 9, 10, 42, 99, 100, 999, 1000, 65535, 99999, 1000000000, 4294967295], width <- [0, 1, 2, 3, 4, 5, 8, 10, 12, 16], mode <- [0 .. 5] ]

divides :: [Call]
divides =
  [ dram helper [fromIntegral n, fromIntegral d] (page 17) (cost n d)
  | (n, d) <- operands, d /= 0
  , (helper, cost) <- [("xm1_rt_idiv", signedDivide), ("xm1_rt_idivmod", signedDivideRemainder)] ]
    ++ [ Call helper [n, 0] Dram (page 17) Nothing | helper <- ["xm1_rt_idiv", "xm1_rt_idivmod"], n <- [0, 1, 0x7fffffff, 0x80000000, 0xffffffff] ]
  where
    operands = [(a, b) | a <- edges, b <- edges] ++ map narrow (take 700 (triples (draws 18)))
    edges = map fromInteger [0, 1, 2, 3, 5, 7, 8, 10, 16, 100, 255, 256, 1000, 65535, 65536, 0x7ffffffe, 0x7fffffff, 0x80000000, 0x80000001, -1000, -256, -10, -7, -3, -2, -1] :: [Int32]
    narrow (a, b, c) = (bits (c .&. 31) a, bits (c `shiftR` 5 .&. 31) b)
    bits count w = fromIntegral (fromIntegral w `shiftR` fromIntegral count :: Int32)

longDivides :: [Call]
longDivides =
  [ dram "xm1_rt_uldivmod" (pair n ++ pair d) (page 19) (unsignedLongDivide n d) | (n, d) <- operands ]
    ++ [ dram "xm1_rt_ldivmod" (pair (fromIntegral n) ++ pair (fromIntegral d)) (page 19) (signedLongDivide n d)
       | (n, d) <- signedOperands ]
  where
    pair :: Word64 -> [Word32]
    pair w = [fromIntegral w, fromIntegral (w `shiftR` 32)]
    operands = [(a, b) | a <- edges, b <- edges] ++ map narrow (take 1100 (triples wide))
    signedOperands =
      [(fromIntegral a :: Int64, fromIntegral b :: Int64) | a <- edges, b <- edges]
        ++ [(fromIntegral a `shiftR` s c, fromIntegral b `shiftR` s (c `shiftR` 6)) | (a, b, c) <- take 700 (triples (drop 5000 wide))]
    s c = fromIntegral (c .&. 63)
    narrow (a, b, c) = (a `shiftR` s c, b `shiftR` s (c `shiftR` 6))
    wide = joined (draws 20)
    joined (a : b : rest) = (fromIntegral a `shiftL` 32 .|. fromIntegral b) : joined rest
    joined _ = []
    edges =
      [ 0, 1, 2, 3, 7, 10, 1000, 65535, 65536, 0x7fffffff, 0x80000000, 0x80000001, 0xffffffff, 0x100000000, 0x100000001, 0x1ffffffff
      , 0x7fffffffffffffff, 0x8000000000000000, 0x8000000000000001, 0xffffffff00000000, 0xfffffffffffffff9, 0xffffffffffffffff ] :: [Word64]
