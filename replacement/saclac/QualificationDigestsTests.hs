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
    , "664db2e8fe15f791affa72e6a41c67f8c833d0774d1b9b8737dee4ef6fcd6ff6"
    )
  , ( "saclac-image.symbols"
    , "fa92a00ac8df32bc065c962d0e972d2f9b54d7e32797355ecd62f368f1d81982"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "fa92a00ac8df32bc065c962d0e972d2f9b54d7e32797355ecd62f368f1d81982"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "fa92a00ac8df32bc065c962d0e972d2f9b54d7e32797355ecd62f368f1d81982"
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
