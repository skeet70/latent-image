module Emulation.JpegCoefficientFixture (fixture, colourFixture) where

import qualified Data.ByteString as B
import Data.Bits (shiftR, testBit)
import Data.List (mapAccumL)
import Data.Word (Word8)
-- Synthetic baseline JPEG with known quantized coefficients, quantizers all
-- one, and fixed four-bit canonical Huffman codes. A block receives absolute
-- DC and the first horizontal AC coefficient (all remaining ACs zero).
fixture :: Int -> Int -> [(Word8, Word8)] -> [(Int, Int, Int)] -> B.ByteString
fixture w h components blocks = B.pack ([255,216] ++ segment 219 (0 : replicate 64 1)
    ++ segment 192 ([8] ++ be16 h ++ be16 w ++ [fromIntegral (length components)]
        ++ concat [[i,s,0] | (i,s) <- components])
    ++ segment 196 ([0] ++ counts 12 ++ [0..11] ++ [16] ++ counts 11 ++ [0..10])
    ++ segment 218 ([fromIntegral (length components)] ++ concat [[i,0] | (i,_) <- components] ++ [0,63,0])
    ++ entropy ++ [255,217])
  where
    be16 n = [fromIntegral (n `shiftR` 8), fromIntegral n]
    segment marker payload = [255,marker] ++ be16 (length payload + 2) ++ payload
    counts n = replicate 3 0 ++ [n] ++ replicate 12 0
    bits n v = [testBit v i | i <- [n-1,n-2..0]]
    code v = let n = length (takeWhile (>0) (iterate (`div` 2) (abs v)))
                 amplitude = if v < 0 then (2^n - 1) + v else v
             in bits 4 n ++ bits n amplitude
    encode prev (c,dc,ac) =
        let old = prev !! c
            next = take c prev ++ [dc] ++ drop (c+1) prev
        in (next, code (dc-old) ++ (if ac == 0 then [] else code ac) ++ replicate 4 False)
    scan = concat (snd (mapAccumL encode (replicate (length components) 0) blocks))
    padded = scan ++ replicate ((-length scan) `mod` 8) True
    octets [] = []
    octets xs = let v = foldl (\a b -> a*2 + if b then 1 else 0) 0 (take 8 xs)
                in (if v == 255 then [255,0] else [v]) ++ octets (drop 8 xs)
    entropy = octets padded

colourFixture :: Int -> Int -> Int -> Int -> (Int -> Int -> (Int,Int,Int)) -> B.ByteString
colourFixture w h sx sy colour = fixture w h [(1,fromIntegral (16*sx+sy)),(2,17),(3,17)]
    (concat [let (y,u,v) = colour x row
             in replicate (sx*sy) (0,dc y,0) ++ [(1,dc u,0),(2,dc v,0)]
            | row <- [0..h `div` (8*sy)-1], x <- [0..w `div` (8*sx)-1]])
  where dc value = (value-128)*8

