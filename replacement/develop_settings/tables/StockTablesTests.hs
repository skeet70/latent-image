module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Replacement.DevelopSettings.StockTables
import System.Environment (getArgs)

check :: String -> Bool -> IO ()
check name ok = unless ok (fail name)

refuses :: Either String a -> Bool
refuses = either (const True) (const False)

list :: [[String]] -> B.ByteString
list rows = C.pack (unlines (map (concat . separated) (["start", "end", "sha256", "reader", "content"] : rows)))
  where
    separated (first : rest) = first : map ('\t' :) rest
    separated [] = []

-- | FIPS 180-2, B.1.
abcDigest :: String
abcDigest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

row :: String -> String -> [String]
row start end = [start, end, abcDigest, "reader", "content"]

main :: IO ()
main = do
  let image text = [Image (Address 0x1000) (C.pack text)]
      found images rows = parseTables (list rows) >>= fmap (map snd) . readTables images
  check "a known table is read from its address" (found (image "..abc.") [row "0x1002" "0x1005"] == Right [C.pack "abc"])
  check "one changed byte refuses" (refuses (found (image "..abd.") [row "0x1002" "0x1005"]))
  check "a table past the image's end refuses" (refuses (found (image "..ab") [row "0x1002" "0x1005"]))
  check "a table before the image refuses" (refuses (found (image "abc") [row "0xfff" "0x1002"]))
  check "overlapping tables refuse" (refuses (parseTables (list [row "0x1002" "0x1005", row "0x1004" "0x1007"])))
  check "an empty table refuses" (refuses (parseTables (list [row "0x1002" "0x1002"])))
  check "a list without tables refuses" (refuses (parseTables (list [])))
  check "a short digest refuses" (refuses (parseTables (list [["0x1002", "0x1005", drop 1 abcDigest, "reader", "content"]])))
  [path] <- getArgs
  committed <- B.readFile path
  either fail (const (pure ())) (parseTables committed)
