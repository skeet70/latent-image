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
    , "3534e02f8e634f6f0c0ccc2cf0f56bb3d2b42cae807262c55580e8ae60bdd889"
    )
  , ( "saclac-image.symbols"
    , "5c6d583bd9e2866a3d7c6f981f15eaa626f2c9a399e057658983ca70ce4fa1e8"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "5c6d583bd9e2866a3d7c6f981f15eaa626f2c9a399e057658983ca70ce4fa1e8"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "5c6d583bd9e2866a3d7c6f981f15eaa626f2c9a399e057658983ca70ce4fa1e8"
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
