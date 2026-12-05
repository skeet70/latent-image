module Main (main) where

import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified FujiAF.Host as H
import Numeric (showHex)
import System.Environment (getArgs)

expected :: [(String, String)]
expected =
  [ ( "saclac-image.elf"
    , "9393306a25b41d5e32f2c929234c8e049f94eb472c4104788b314977e661bd71"
    )
  , ( "saclac-image.symbols"
    , "1ee954a87513fc555bd6b6bf73e73ab0293599ecc53cc43f5d65926ce9ceb987"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "1ee954a87513fc555bd6b6bf73e73ab0293599ecc53cc43f5d65926ce9ceb987"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "1ee954a87513fc555bd6b6bf73e73ab0293599ecc53cc43f5d65926ce9ceb987"
    )
  ]

main :: IO ()
main = do
  paths <- getArgs
  H.ensure (length paths == length expected) "expected four artifact paths"
  mapM_ check (zip expected paths)
  where
    check ((label, want), path) = do
      got <- hexDigest <$> BL.readFile path
      H.ensure (got == want) (label ++ " digest " ++ got ++ " /= " ++ want)

hexDigest :: BL.ByteString -> String
hexDigest = concatMap byte . B.unpack . SHA256.hashlazy
  where
    byte value =
      let digits = showHex value ""
      in if length digits == 1 then '0' : digits else digits
