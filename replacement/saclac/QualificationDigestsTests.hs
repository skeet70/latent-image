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
    , "b86069ad95d6b56703d8c8841b50056aa55733c88fb58aebf2f1fe543d92a72c"
    )
  , ( "saclac-image.symbols"
    , "19d5d4652b7ea95ee1d0687ef9e206b9be4512566a87db6768db5ed3e2767772"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "19d5d4652b7ea95ee1d0687ef9e206b9be4512566a87db6768db5ed3e2767772"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "19d5d4652b7ea95ee1d0687ef9e206b9be4512566a87db6768db5ed3e2767772"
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
