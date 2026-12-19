{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import qualified A32
import qualified Data.ByteString as B
import Data.Bits (shiftL, (.|.))
import Data.List (find, intercalate, sortOn)
import Data.Maybe (mapMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import System.Environment (getArgs)

data Extent = Extent { entry :: Word32, low :: Word32, high :: Word32 } deriving (Show)
data Code = Code Word32 Word32 deriving (Show)
data Image = Image Word32 B.ByteString FilePath deriving (Show)

hex :: Word32 -> String
hex v = "0x" ++ let s = showHex v "" in replicate (8 - length s) '0' ++ s

word32 :: B.ByteString -> Int -> Word32
word32 bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (at + i))) 0 [0 .. 3]

linesOf :: FilePath -> IO [String]
linesOf path = lines <$> readFile path

parseExtent :: String -> Maybe Extent
parseExtent line = case words line of
  (e : l : h : _) -> Just (Extent (read e) (read l) (read h))
  _ -> Nothing

parseCode :: String -> Maybe Code
parseCode line = case words line of
  (a : b : _) -> Just (Code (read a) (read b))
  _ -> Nothing

parseImage :: String -> Maybe (Word32, FilePath)
parseImage line = case words line of
  [base, path] -> Just (read base, path)
  _ -> Nothing

main :: IO ()
main = do
  [extentPath, codePath, imagePath, outPath] <- getArgs
  extents <- mapMaybe parseExtent <$> linesOf extentPath
  codes <- mapMaybe parseCode <$> linesOf codePath
  specs <- mapMaybe parseImage <$> linesOf imagePath
  images <- mapM (\(base, path) -> Image base <$> B.readFile path <*> pure path) specs
  let owner address = find (\e -> low e <= address && address < high e) extents
      inCode address = any (\(Code a b) -> a <= address && address < b) codes
      targetBytes address = do
        image <- find (\(Image base bytes _) -> base <= address && toInteger address < toInteger base + toInteger (B.length bytes)) images
        let Image base bytes _ = image
            offset = fromIntegral (address - base)
        pure (B.take 16 (B.drop offset bytes))
  rows <- pure
    [ (kind, image, site, word, link, target, e, inCode site, targetBytes target)
    | Image base bytes image <- images
    , let count = B.length bytes `div` 4
    , index <- [0 .. count - 1]
    , let offset = index * 4
          site = base + fromIntegral offset
          word = word32 bytes offset
    , (kind, link, target) <- case A32.decode site word of
        A32.Branch _ linked to | inCode site -> [("branch", linked, to)]
        _ -> [("literal", False, word)]
    , Just e <- [owner target]
    , target /= entry e
    , site < low e || site >= high e
    ]
  let rows' = sortOn (\(_,_,site,_,_,_,_,_,_) -> site) rows
      counts kind = length [() | (k,_,_,_,_,_,_,_,_) <- rows' , k == kind]
  writeFile outPath (unlines
    [ intercalate "\t" ([kind, image, hex site, hex word, if link then "bl" else "b", hex target,
                          hex (entry e), show (target - entry e), if live then "live" else "dead",
                          maybe "" (hex . word32' 0) bytes]
                        :: [String])
    | (kind, image, site, word, link, target, e, live, bytes) <- rows' ])
  putStrLn ("branch=" ++ show (counts "branch") ++ " literal=" ++ show (counts "literal")
    ++ " live=" ++ show (length [() | (_,_,_,_,_,_,_,True,_) <- rows'])
    ++ " dead=" ++ show (length [() | (_,_,_,_,_,_,_,False,_) <- rows']))
  where
    word32' at bytes = word32 bytes at
