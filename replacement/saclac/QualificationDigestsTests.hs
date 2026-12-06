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
    , "e2d1fcec3abe388f7374b9ba261221e971230a6cfb684103c40f6300bd6e9ad0"
    )
  , ( "saclac-image.symbols"
    , "a79767fc6a6e666cb127fa938cb6358371021069017072985cda3f5edbbe0408"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "a79767fc6a6e666cb127fa938cb6358371021069017072985cda3f5edbbe0408"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "a79767fc6a6e666cb127fa938cb6358371021069017072985cda3f5edbbe0408"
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
