-- | g2scan EXTENTS CODE IMAGES OUT: `Replacement.ShimCheck.ReferenceCensus` over files. EXTENTS holds "entry low high"
-- lines, CODE "start end" lines, IMAGES "base path" lines (decimal); OUT gets one tab-separated row per reference.
module Main (main) where

import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import Data.List (find, intercalate, sortOn)
import Data.Maybe (mapMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.ShimCheck.ReferenceCensus
import System.Environment (getArgs)

hex :: Word32 -> String
hex v = "0x" ++ let s = showHex v "" in replicate (8 - length s) '0' ++ s

word32 :: B.ByteString -> Int -> Word32
word32 bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (at + i))) 0 [0 .. 3]

main :: IO ()
main = do
  [extentPath, codePath, imagePath, outPath] <- getArgs
  extents <- mapMaybe parseExtent . lines <$> readFile extentPath
  codes <- mapMaybe parsePair . lines <$> readFile codePath
  specs <- mapMaybe parseImage . lines <$> readFile imagePath
  images <- mapM (\(base, path) -> (\bytes -> (base, bytes, path)) <$> B.readFile path) specs
  let inCode address = any (\(a, b) -> a <= address && address < b) codes
      targetBytes address = do
        (base, bytes, _) <- find (\(base, bytes, _) -> base <= address && toInteger address < toInteger base + toInteger (B.length bytes)) images
        pure (B.take 16 (B.drop (fromIntegral (address - base)) bytes))
      rows = sortOn (referenceSite . snd)
        [(path, ref) | (base, bytes, path) <- images, ref <- references inCode [(base, bytes)] extents]
      counts kind = length [() | (_, ref) <- rows, kindName (referenceKind ref) == kind]
      live ref = inCode (referenceSite ref)
  writeFile outPath (unlines
    [ intercalate "\t"
        [ kindName (referenceKind ref), path, hex (referenceSite ref), hex (referenceWord ref)
        , case referenceKind ref of Branch True -> "bl"; _ -> "b"
        , hex (referenceTarget ref), hex (extentEntry (referenceExtent ref))
        , show (referenceTarget ref - extentEntry (referenceExtent ref)), if live ref then "live" else "dead"
        , maybe "" (hex . (`word32` 0)) (targetBytes (referenceTarget ref)) ]
    | (path, ref) <- rows ])
  putStrLn ("branch=" ++ show (counts "branch") ++ " literal=" ++ show (counts "literal")
    ++ " live=" ++ show (length (filter (live . snd) rows)) ++ " dead=" ++ show (length (filter (not . live . snd) rows)))
  where
    kindName (Branch _) = "branch"
    kindName Literal = "literal"
    parseExtent line = case words line of
      (e : l : h : _) -> Just (Extent (read e) (read l) (read h))
      _ -> Nothing
    parsePair line = case words line of
      (a : b : _) -> Just (read a, read b)
      _ -> Nothing
    parseImage line = case words line of
      [base, path] -> Just (read base :: Word32, path)
      _ -> Nothing
