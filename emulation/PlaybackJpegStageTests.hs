{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Codec.Picture (DynamicImage (..), Image, PixelRGB8 (..), PixelYCbCr8 (..), convertRGB8, decodeJpeg, imageHeight, imageWidth, pixelAt)
import Control.Monad (forM_, unless)
import Data.Aeson (Value (..), object, toJSON, (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (shiftR, testBit)
import qualified Data.ByteString as B
import Data.List (mapAccumL)
import Data.Word (Word8, Word32)
import qualified Emulation.PlaybackDecode as Decode
import System.Environment (getArgs)
import System.Process (readProcess)

check :: String -> Bool -> IO ()
check label held = unless held (ioError (userError label))

right :: Either String a -> IO a
right = either (ioError . userError) pure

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

imageBytes :: (p -> [Word8]) -> Image p -> (Image p -> Int -> Int -> p) -> B.ByteString
imageBytes components image pixel = B.pack (concat [components (pixel image x y) | y <- [0..imageHeight image-1], x <- [0..imageWidth image-1]])

rgbBytes :: DynamicImage -> B.ByteString
rgbBytes dynamic = imageBytes (\(PixelRGB8 r g b) -> [r,g,b]) (convertRGB8 dynamic) pixelAt

nativeBytes :: DynamicImage -> IO B.ByteString
nativeBytes (ImageYCbCr8 image) = pure (imageBytes (\(PixelYCbCr8 y u v) -> [y,u,v]) image pixelAt)
nativeBytes (ImageY8 image) = pure (imageBytes (:[]) image pixelAt)
nativeBytes _ = ioError (userError "unexpected reference native colour space")

stage :: FilePath -> [String] -> B.ByteString -> IO B.ByteString
stage executable args bytes = B.pack . read <$> readProcess executable args (unwords (map show (B.unpack bytes)))

packStage :: FilePath -> Int -> Int -> B.ByteString -> IO B.ByteString
packStage executable w shift = stage executable ["pack",show w,show shift]

paddedRows :: Int -> Int -> [B.ByteString] -> B.ByteString
paddedRows pitch rows visible = B.concat ([row <> B.replicate (2*pitch-B.length row) 0 | row <- visible]
    ++ replicate (rows-length visible) (B.replicate (2*pitch) 0))

-- Independently derived full-range BT.601 primary colours, rounded box
-- means and shared chroma pairs; right and bottom tails are not sampled.
packing :: FilePath -> IO ()
packing executable = do
  let primaries = B.pack [255,0,0, 0,255,0, 0,0,255, 255,255,255]
  actual <- packStage executable 4 0 primaries
  check "RGB primaries, pair order, chroma ties and pitch/row padding" (actual == paddedRows 16 8 [B.pack [76,150,65,138,29,255,192,118]])
  let rgb x y
        | x == 8 || y == 4 = [255,0,255]
        | y >= 2 = case x `div` 2 of 0 -> [255,255,255]; 1 -> [0,0,0]; 2 -> [1,1,1]; _ -> [2,2,2]
        | x < 2 = case (x,y) of (0,0) -> [255,0,0]; (1,0) -> [0,255,0]; (0,1) -> [0,0,255]; _ -> [255,255,255]
        | x < 4 = if y == 0 then [255,0,0] else [0,0,0]
        | x < 6 = [0,0,255]
        | otherwise = [0,255,0]
      expected = paddedRows 16 8 (map B.pack [[128,38,117,160,29,150,150,64],[255,0,128,128,1,2,128,128]])
  forM_ [1..3 :: Int] $ \shift -> do
    let repeatBy = 2^(shift-1)
        pixels = B.pack (concat [rgb (x `div` repeatBy) (y `div` repeatBy) | y <- [0..5*repeatBy-1], x <- [0..9*repeatBy-1]])
    scaled <- packStage executable (9*repeatBy) shift pixels
    check ("RGB box (half-up), partial edge discard and YYCbCr packing shift=" ++ show shift) (scaled == expected)

fields :: Int -> [(Int, Word32)] -> B.ByteString
fields size values = B.pack [maybe 0 (\v -> fromIntegral (v `shiftR` (8*(i `mod` 4)))) (lookup (i-i `mod` 4) values) | i <- [0..size-1]]

-- Exercise the existing independent reference through its public comparison,
-- checking exact differences, not an agreement threshold.
reference :: B.ByteString -> Int -> B.ByteString -> IO Value
reference jpeg shift output = do
  let n = fromIntegral (B.length jpeg); cap = fromIntegral (B.length output)
      params = fields 0x78 [(8,0x10000),(12,n),(16,0x20000),(0x1c,cap),(0x20,1),(0x24,fromIntegral shift)]
      regs = fields 16 [(0,0x20000),(4,cap),(8,0x10000),(12,n)]
  a <- right (Decode.snapshot [params,regs,jpeg,B.empty])
  b <- right (Decode.snapshot [params,regs,jpeg,output])
  right (Decode.inspect jpeg a (Decode.withEndpoint (0x20000+cap) b))

comparePacked :: FilePath -> String -> Int -> B.ByteString -> B.ByteString -> B.ByteString -> IO ()
comparePacked executable label w jpeg jpRGB zuneRGB = forM_ [0..3] $ \shift -> do
  let scaled = w `shiftR` shift
  whenEven scaled $ do
    jp <- packStage executable w shift jpRGB
    zune <- packStage executable w shift zuneRGB
    report <- reference jpeg shift jp
    case report of
      Object obj -> check "same RGB yields exactly same packed output as reference" (KM.lookup "exact_match" obj == Just (Bool True))
      _ -> ioError (userError "missing comparison")
    actual <- reference jpeg shift zune
    let differences = [(i,a,b) | (i,(a,b)) <- zip [0..] (B.zip zune jp), a /= b]
        difference = length differences
        first = [object ["byte_offset" .= (i :: Int), "actual" .= a, "reference" .= b] | (i,a,b) <- take 16 differences]
    case actual of
      Object obj -> do
        check "exact difference count preserved" (KM.lookup "different_bytes" obj == Just (toJSON difference) && KM.lookup "exact_match" obj == Just (Bool (difference == 0)))
        check "exact first difference witnesses preserved" (KM.lookup "first_differences" obj == Just (toJSON first))
        putStrLn (label ++ " shift=" ++ show shift ++ " packed differing bytes=" ++ show difference ++ " channel metrics=" ++ show (map (`KM.lookup` obj) ["y","cb","cr"]))
      _ -> ioError (userError "missing comparison")
  where whenEven scaled action = if scaled >= 2 && even scaled then action else pure ()

reportDelta :: String -> B.ByteString -> B.ByteString -> IO ()
reportDelta label a b = do
  check (label ++ " equal stage dimensions") (B.length a == B.length b)
  let differences = [abs (fromIntegral x - fromIntegral y :: Int) | (x,y) <- B.zip a b, x /= y]
  putStrLn (label ++ ": differing samples=" ++ show (length differences) ++ " of " ++ show (B.length a) ++ ", max=" ++ show (maximum (0:differences)))

colourCase :: FilePath -> IO ()
colourCase executable = do
  let jpeg = colourFixture 8 8 1 1 (\_ _ -> (30,9,4))
      ycc = B.concat (replicate 64 (B.pack [30,9,4]))
      -- BT.601 inverse gives negative red/blue (clipped) and green near 159.5.
      -- The two fixed-point approximations straddle that rounding boundary.
      jpExpected = B.concat (replicate 64 (B.pack [0,160,0]))
      zuneExpected = B.concat (replicate 64 (B.pack [0,159,0]))
  dynamic <- right (decodeJpeg jpeg)
  jp <- nativeBytes dynamic
  zy <- stage executable ["ycc"] jpeg
  zr <- stage executable ["rgb"] jpeg
  check "DC-only 4:4:4 native samples exact before colour conversion" (jp == ycc && zy == ycc)
  check "conversion-only RGB rounding witness" (rgbBytes dynamic == jpExpected && zr == zuneExpected)
  reportDelta "444 native YCbCr" jp zy
  reportDelta "444 RGB" (rgbBytes dynamic) zr
  comparePacked executable "444 (conversion only)" 8 jpeg (rgbBytes dynamic) zr

chromaCase :: FilePath -> Int -> IO ()
chromaCase executable sy = do
  let w = 32; h = 16*sy
      colour x y = (128, if x == 0 then 96 else 160, if y == 0 then 96 else 160)
      jpeg = colourFixture w h 2 sy colour
      jpExpected = B.pack (concat [[128,if x < 16 then 96 else 160,if y < 8*sy then 96 else 160] | y <- [0..h-1], x <- [0..w-1]])
      horizontal x | x < 15 = 96 | x == 15 = 112 | x == 16 = 144 | otherwise = 160
      vertical y | sy == 1 = if y < 8 then 96 else 160
                 | y < 15 = 96 | y == 15 = 112 | y == 16 = 144 | otherwise = 160
      zuneExpected = B.pack (concat [[128,horizontal x,vertical y] | y <- [0..h-1], x <- [0..w-1]])
      name = if sy == 1 then "422" else "420"
  dynamic <- right (decodeJpeg jpeg)
  jp <- nativeBytes dynamic
  zy <- stage executable ["ycc"] jpeg
  zr <- stage executable ["rgb"] jpeg
  check (name ++ " DC block replication expected") (jp == jpExpected)
  check (name ++ " centered linear interpolation expected") (zy == zuneExpected)
  reportDelta (name ++ " native YCbCr before RGB") jp zy
  reportDelta (name ++ " RGB") (rgbBytes dynamic) zr
  comparePacked executable (name ++ " (chroma edges)") w jpeg (rgbBytes dynamic) zr

idctCase :: FilePath -> IO ()
idctCase executable = do
  let coefficients = [17,49,51,56,124,168,199,280]
      jpeg = fixture 64 8 [(1,17)] [(0,0,a) | a <- coefficients]
      -- T.81 inverse DCT with only F(1,0) nonzero; no colour conversion or
      -- interpolation. Choose coefficients near half-sample thresholds.
      real = [128 + fromIntegral a * cos (fromIntegral (2*x+1) * pi / 16) / sqrt 32 :: Double | a <- coefficients, x <- [0..7 :: Int]]
      ideal = B.pack (concat (replicate 8 [fromIntegral (floor (v+0.5) :: Int) | v <- real]))
      -- These coefficients select samples within 0.005 of a half-integer
      -- before running either decoder. Check that differences occur only
      -- there and that either rounded result brackets the analytical value.
      plausible v sample
        | abs (v - (fromIntegral (floor v :: Int) + 0.5)) < 0.005 = fromIntegral sample `elem` ([floor v, ceiling v] :: [Int])
        | otherwise = fromIntegral sample == (floor (v+0.5) :: Int)
  dynamic <- right (decodeJpeg jpeg)
  jp <- nativeBytes dynamic
  zy <- stage executable ["luma"] jpeg
  zr <- stage executable ["rgb"] jpeg
  reportDelta "grayscale IDCT: reference versus mathematical nearest" jp ideal
  reportDelta "grayscale IDCT: zune versus mathematical nearest" zy ideal
  reportDelta "grayscale IDCT: reference versus zune" jp zy
  check "only the selected half-sample IDCT boundaries differ from analytical nearest" (and (zipWith plausible (cycle real) (B.unpack jp)) && and (zipWith plausible (cycle real) (B.unpack zy)))
  putStrLn ("grayscale first row (ideal, reference, zune): " ++ show (zip3 (B.unpack (B.take 64 ideal)) (B.unpack (B.take 64 jp)) (B.unpack (B.take 64 zy))))
  check "grayscale luma to RGB is replication" (zr == B.concatMap (B.replicate 3) zy && rgbBytes dynamic == B.concatMap (B.replicate 3) jp)
  comparePacked executable "grayscale (IDCT only)" 64 jpeg (rgbBytes dynamic) zr

main :: IO ()
main = do
  [executable] <- getArgs
  packing executable
  colourCase executable
  chromaCase executable 1
  chromaCase executable 2
  idctCase executable
