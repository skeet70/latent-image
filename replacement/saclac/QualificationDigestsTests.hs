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
    , "536976f22c806b7f3a583deffc7c06acdc8767eda8039e285b0d5943aabe8cac"
    )
  , ( "saclac-image.symbols"
    , "f411ee0d919a15eb246014b0168e3ab933a56315fb20609cd9c37e86e5701f1d"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "f411ee0d919a15eb246014b0168e3ab933a56315fb20609cd9c37e86e5701f1d"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "f411ee0d919a15eb246014b0168e3ab933a56315fb20609cd9c37e86e5701f1d"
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
